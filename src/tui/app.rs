use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use arboard::Clipboard;
use crossterm::ExecutableCommand;
use crossterm::event::{Event, EventStream, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures_util::{FutureExt, StreamExt};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::client::{ApiClient, ChatMessage, StreamEvent, Usage};
use crate::config::{self, Config};
use crate::error::redact;

use super::input::{InputAction, SLASH_COMMANDS, autocomplete_slash, map_key};
use super::markdown::last_code_block;
use super::ui;

pub const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Error,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub hint: Option<String>,
}

pub struct App {
    pub cfg: Config,
    token: String,
    pub messages: Vec<Message>,
    pub input: String,
    cursor: usize,
    pub scroll: usize,
    pub follow_bottom: bool,
    pub streaming: bool,
    pub stream_buf: String,
    pub spinner_idx: usize,
    pub ctrl_c_armed: bool,
    ctrl_c_at: Option<Instant>,
    usage: Option<Usage>,
    cancel_tx: Option<mpsc::Sender<()>>,
    stream_rx: Option<mpsc::UnboundedReceiver<StreamResult>>,
    stream_handle: Option<JoinHandle<()>>,
    should_quit: bool,
}

enum StreamResult {
    Delta(String),
    Usage(Usage),
    Done,
    Error(String),
}

impl App {
    fn new(cfg: Config, token: String) -> Self {
        Self {
            cfg,
            token,
            messages: Vec::new(),
            input: String::new(),
            cursor: 0,
            scroll: 0,
            follow_bottom: true,
            streaming: false,
            stream_buf: String::new(),
            spinner_idx: 0,
            ctrl_c_armed: false,
            ctrl_c_at: None,
            usage: None,
            cancel_tx: None,
            stream_rx: None,
            stream_handle: None,
            should_quit: false,
        }
    }

    pub fn usage_label(&self) -> Option<String> {
        self.usage.as_ref().map(|u| {
            if u.total_tokens > 0 {
                format!("{} tok", format_tokens(u.total_tokens))
            } else {
                format!(
                    "{}+{} tok",
                    format_tokens(u.prompt_tokens),
                    format_tokens(u.completion_tokens)
                )
            }
        })
    }

    fn chat_history(&self) -> Vec<ChatMessage> {
        let mut out = vec![ChatMessage::system(&self.cfg.system_prompt)];
        for m in &self.messages {
            match m.role {
                Role::User => out.push(ChatMessage::user(&m.content)),
                Role::Assistant => out.push(ChatMessage::assistant(&m.content)),
                _ => {}
            }
        }
        out
    }

    fn push_error(&mut self, msg: impl Into<String>, hint: Option<String>) {
        self.messages.push(Message {
            role: Role::Error,
            content: msg.into(),
            hint,
        });
        self.follow_bottom = true;
    }

    fn clear_chat(&mut self) {
        self.messages.clear();
        self.stream_buf.clear();
        self.usage = None;
        self.follow_bottom = true;
    }

    async fn start_stream(&mut self, prompt: String) {
        self.messages.push(Message {
            role: Role::User,
            content: prompt.clone(),
            hint: None,
        });
        self.streaming = true;
        self.stream_buf.clear();
        self.follow_bottom = true;

        let mut history = self.chat_history();
        // chat_history already includes the user message we just pushed
        let _ = &mut history;

        let client = ApiClient::new(&self.cfg.base_url, &self.token);
        let model = self.cfg.model.clone();
        let token = self.token.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let (cancel_tx, mut cancel_rx) = mpsc::channel::<()>(1);
        self.cancel_tx = Some(cancel_tx);
        self.stream_rx = Some(rx);

        let handle = tokio::spawn(async move {
            let messages = history;
            let stream = match client.stream_chat(&model, &messages).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(StreamResult::Error(redact(&e.to_string(), &token)));
                    return;
                }
            };
            let mut stream = stream;
            loop {
                tokio::select! {
                    _ = cancel_rx.recv() => {
                        let _ = tx.send(StreamResult::Done);
                        break;
                    }
                    item = stream.next() => {
                        match item {
                            Some(Ok(StreamEvent::Delta(d))) => {
                                if tx.send(StreamResult::Delta(d)).is_err() { break; }
                            }
                            Some(Ok(StreamEvent::Usage(u))) => {
                                let _ = tx.send(StreamResult::Usage(u));
                            }
                            Some(Ok(StreamEvent::Done)) => {
                                let _ = tx.send(StreamResult::Done);
                                break;
                            }
                            Some(Err(e)) => {
                                let _ = tx.send(StreamResult::Error(redact(&e.to_string(), &token)));
                                break;
                            }
                            None => {
                                let _ = tx.send(StreamResult::Done);
                                break;
                            }
                        }
                    }
                }
            }
        });
        self.stream_handle = Some(handle);
    }

    fn cancel_stream(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.try_send(());
        }
    }

    fn finish_stream(&mut self) {
        self.streaming = false;
        if !self.stream_buf.is_empty() {
            self.messages.push(Message {
                role: Role::Assistant,
                content: std::mem::take(&mut self.stream_buf),
                hint: None,
            });
        }
        self.cancel_tx = None;
        self.stream_rx = None;
        if let Some(h) = self.stream_handle.take() {
            h.abort();
        }
    }

    async fn handle_slash(&mut self, cmd_line: &str) -> Result<()> {
        let mut parts = cmd_line.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "/help" => {
                self.messages.push(Message {
                    role: Role::System,
                    content: HELP_TEXT.into(),
                    hint: None,
                });
            }
            "/clear" => self.clear_chat(),
            "/exit" | "/quit" => self.should_quit = true,
            "/model" => {
                if arg.is_empty() {
                    self.messages.push(Message {
                        role: Role::System,
                        content: format!("Current model: {}", self.cfg.model),
                        hint: None,
                    });
                } else {
                    self.cfg.model = arg.to_string();
                    let path = config::config_path()?;
                    config::save_config(&path, &self.cfg)?;
                    self.messages.push(Message {
                        role: Role::System,
                        content: format!("Model set to {}", self.cfg.model),
                        hint: None,
                    });
                }
            }
            "/config" => {
                // Leave TUI briefly — caller handles by quitting to wizard? We run inline note.
                self.messages.push(Message {
                    role: Role::System,
                    content: "Exit and run `ask config` to change API settings.".into(),
                    hint: None,
                });
            }
            "/copy" => {
                let src = self
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == Role::Assistant)
                    .map(|m| m.content.as_str())
                    .unwrap_or("");
                match last_code_block(src) {
                    Some(code) => match Clipboard::new().and_then(|mut c| c.set_text(code)) {
                        Ok(()) => {
                            self.messages.push(Message {
                                role: Role::System,
                                content: "Copied last code block to clipboard.".into(),
                                hint: None,
                            });
                        }
                        Err(e) => self.push_error(format!("Clipboard error: {e}"), None),
                    },
                    None => {
                        self.push_error("No code block found in the last assistant reply.", None)
                    }
                }
            }
            "/save" => {
                let path = if arg.is_empty() {
                    PathBuf::from(format!("ask-chat-{}.md", chrono_like_stamp()))
                } else {
                    PathBuf::from(arg)
                };
                let md = export_markdown(&self.messages);
                match std::fs::write(&path, md) {
                    Ok(()) => self.messages.push(Message {
                        role: Role::System,
                        content: format!("Saved to {}", path.display()),
                        hint: None,
                    }),
                    Err(e) => self.push_error(format!("Save failed: {e}"), None),
                }
            }
            _ => {
                self.push_error(format!("Unknown command: {cmd}"), Some("Try /help".into()));
            }
        }
        Ok(())
    }

    async fn on_send(&mut self) -> Result<()> {
        let text = self.input.trim().to_string();
        if text.is_empty() || self.streaming {
            return Ok(());
        }
        self.input.clear();
        self.cursor = 0;
        self.ctrl_c_armed = false;

        if text.starts_with('/') {
            self.handle_slash(&text).await?;
            return Ok(());
        }

        self.start_stream(text).await;
        Ok(())
    }

    fn apply_input_action(&mut self, action: InputAction) -> Result<bool> {
        // returns whether to send
        match action {
            InputAction::None => {}
            InputAction::Send => return Ok(true),
            InputAction::Quit => self.should_quit = true,
            InputAction::Cancel => {
                if self.streaming {
                    self.cancel_stream();
                    self.finish_stream();
                    self.messages.push(Message {
                        role: Role::System,
                        content: "(cancelled)".into(),
                        hint: None,
                    });
                    self.ctrl_c_armed = false;
                } else {
                    self.ctrl_c_armed = true;
                    self.ctrl_c_at = Some(Instant::now());
                }
            }
            InputAction::ClearInput => {
                self.input.clear();
                self.cursor = 0;
            }
            InputAction::ClearChat => self.clear_chat(),
            InputAction::ScrollUp => {
                self.follow_bottom = false;
                self.scroll = self.scroll.saturating_sub(1);
            }
            InputAction::ScrollDown => {
                self.scroll = self.scroll.saturating_add(1);
            }
            InputAction::PageUp => {
                self.follow_bottom = false;
                self.scroll = self.scroll.saturating_sub(10);
            }
            InputAction::PageDown => {
                self.scroll = self.scroll.saturating_add(10);
            }
            InputAction::InsertNewline => {
                self.input.insert(self.cursor, '\n');
                self.cursor += 1;
            }
            InputAction::Char(c) => {
                self.input.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                self.ctrl_c_armed = false;
            }
            InputAction::Backspace => {
                if self.cursor > 0 {
                    let prev = self.input[..self.cursor]
                        .chars()
                        .next_back()
                        .map(|c| c.len_utf8())
                        .unwrap_or(0);
                    let start = self.cursor - prev;
                    self.input.replace_range(start..self.cursor, "");
                    self.cursor = start;
                }
            }
            InputAction::Delete => {
                if self.cursor < self.input.len() {
                    let next = self.input[self.cursor..]
                        .chars()
                        .next()
                        .map(|c| c.len_utf8())
                        .unwrap_or(0);
                    self.input
                        .replace_range(self.cursor..self.cursor + next, "");
                }
            }
            InputAction::Left => {
                if self.cursor > 0 {
                    let prev = self.input[..self.cursor]
                        .chars()
                        .next_back()
                        .map(|c| c.len_utf8())
                        .unwrap_or(0);
                    self.cursor -= prev;
                }
            }
            InputAction::Right => {
                if self.cursor < self.input.len() {
                    let next = self.input[self.cursor..]
                        .chars()
                        .next()
                        .map(|c| c.len_utf8())
                        .unwrap_or(0);
                    self.cursor += next;
                }
            }
            InputAction::Home => self.cursor = 0,
            InputAction::End => self.cursor = self.input.len(),
            InputAction::TabComplete => {
                if let Some(full) = autocomplete_slash(self.input.trim()) {
                    self.input = full.to_string();
                    self.cursor = self.input.len();
                }
            }
        }
        Ok(false)
    }
}

const HELP_TEXT: &str = "\
Commands:
  /help     Show this help
  /clear    Clear the conversation
  /model    Show or set model (/model gpt-4o)
  /config   Reminder to run ask config
  /copy     Copy last code block to clipboard
  /save     Export chat to Markdown
  /exit     Quit

Keys:
  Enter           Send
  Shift/Alt+Enter Newline
  Ctrl+C          Cancel stream / quit (press twice)
  Esc             Clear input
  Ctrl+L          Clear chat
  PageUp/Down     Scroll";

fn format_tokens(n: u32) -> String {
    if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

fn chrono_like_stamp() -> String {
    use std::time::SystemTime;
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn export_markdown(messages: &[Message]) -> String {
    let mut out = String::from("# ask chat\n\n");
    for m in messages {
        match m.role {
            Role::User => {
                out.push_str("## You\n\n");
                out.push_str(&m.content);
                out.push_str("\n\n");
            }
            Role::Assistant => {
                out.push_str("## Assistant\n\n");
                out.push_str(&m.content);
                out.push_str("\n\n");
            }
            Role::System | Role::Error => {}
        }
    }
    out
}

pub async fn run_tui(cfg: Config, token: String) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(cfg, token);
    let mut events = EventStream::new();
    let mut spinner = tokio::time::interval(Duration::from_millis(80));

    let result = loop {
        terminal.draw(|f| ui::draw(f, &app))?;

        if app.should_quit {
            break Ok(());
        }

        // Expire ctrl-c arm after 1.5s
        if app.ctrl_c_armed
            && app
                .ctrl_c_at
                .is_some_and(|t| t.elapsed() > Duration::from_millis(1500))
        {
            app.ctrl_c_armed = false;
        }

        tokio::select! {
            _ = spinner.tick() => {
                if app.streaming {
                    app.spinner_idx = app.spinner_idx.wrapping_add(1);
                }
            }
            ev = events.next().fuse() => {
                let Some(Ok(ev)) = ev else { continue };
                if let Event::Key(key) = ev {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    // Second Ctrl+C while armed → quit
                    let mut action = map_key(key, app.streaming, app.ctrl_c_armed);
                    if matches!(action, InputAction::Cancel) && app.ctrl_c_armed && !app.streaming {
                        action = InputAction::Quit;
                    }
                    let send = app.apply_input_action(action)?;
                    if send {
                        app.on_send().await?;
                    }
                }
            }
            item = async {
                match app.stream_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(item) = item {
                    match item {
                        StreamResult::Delta(d) => {
                            app.stream_buf.push_str(&d);
                            app.follow_bottom = true;
                        }
                        StreamResult::Usage(u) => app.usage = Some(u),
                        StreamResult::Done => app.finish_stream(),
                        StreamResult::Error(e) => {
                            app.finish_stream();
                            let hint = if e.to_lowercase().contains("token")
                                || e.to_lowercase().contains("401")
                                || e.to_lowercase().contains("auth")
                            {
                                Some("Run `ask config`".into())
                            } else {
                                None
                            };
                            app.push_error(e, hint);
                        }
                    }
                }
            }
        }
    };

    disable_raw_mode()?;
    terminal.backend_mut().execute(LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

// silence unused warning for SLASH_COMMANDS re-export usage in help
#[allow(dead_code)]
fn _slash_list() -> &'static [&'static str] {
    SLASH_COMMANDS
}
