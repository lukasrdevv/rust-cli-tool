use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;

use crate::client::{ApiClient, ChatMessage, StreamEvent};
use crate::config::Config;

pub const MAX_FILE_BYTES: u64 = 100 * 1024;

pub struct OneshotOpts {
    pub plain: bool,
    pub no_color: bool,
}

/// Run a single question (optionally with file/stdin context) and stream the answer.
pub async fn run(
    cfg: &Config,
    token: &str,
    prompt: &str,
    file: Option<&Path>,
    opts: OneshotOpts,
) -> Result<()> {
    let mut user_content = String::new();

    if let Some(path) = file {
        let meta =
            std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
        if meta.len() > MAX_FILE_BYTES {
            bail!(
                "File too large ({} bytes). Max is {} bytes (~100 KB).",
                meta.len(),
                MAX_FILE_BYTES
            );
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        user_content.push_str("Explain this file:\n\n```\n");
        user_content.push_str(&text);
        user_content.push_str("\n```\n");
        if !prompt.is_empty() {
            user_content.push('\n');
            user_content.push_str(prompt);
        }
    } else {
        // Piped stdin
        if !io::stdin().is_terminal() {
            let mut stdin_buf = String::new();
            io::stdin()
                .lock()
                .read_to_string(&mut stdin_buf)
                .context("failed to read stdin")?;
            if !stdin_buf.trim().is_empty() {
                user_content.push_str("Context from stdin:\n\n```\n");
                user_content.push_str(&stdin_buf);
                user_content.push_str("\n```\n\n");
            }
        }
        user_content.push_str(prompt);
    }

    if user_content.trim().is_empty() {
        bail!("No prompt provided. Try: ask \"your question\"");
    }

    let client = ApiClient::new(&cfg.base_url, token);
    let messages = vec![
        ChatMessage::system(&cfg.system_prompt),
        ChatMessage::user(user_content),
    ];

    let mut stream = client.stream_chat(&cfg.model, &messages).await?;
    let use_color = !opts.no_color && !opts.plain && io::stdout().is_terminal();
    let mut stdout = io::stdout().lock();
    let mut saw_content = false;

    while let Some(ev) = stream.next().await {
        match ev? {
            StreamEvent::Delta(text) => {
                saw_content = true;
                if opts.plain || !use_color {
                    write!(stdout, "{text}")?;
                } else {
                    // Lightweight live stream: print raw; markdown polish is TUI-only
                    write!(stdout, "{text}")?;
                }
                stdout.flush()?;
            }
            StreamEvent::Usage(_) | StreamEvent::Done => {}
        }
    }

    if saw_content {
        writeln!(stdout)?;
    }
    Ok(())
}

/// `ask explain <path>` shorthand.
pub async fn explain(cfg: &Config, token: &str, path: &Path, opts: OneshotOpts) -> Result<()> {
    run(
        cfg,
        token,
        "Explain this code clearly and concisely.",
        Some(path),
        opts,
    )
    .await
}
