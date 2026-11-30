use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use super::app::{App, Role, SPINNER_FRAMES};
use super::input::autocomplete_slash;
use super::markdown::render_markdown;

const ACCENT: Color = Color::Rgb(100, 180, 255);
const DIM: Color = Color::Rgb(110, 110, 120);
const ERR: Color = Color::Rgb(220, 100, 100);
const BG_BORDER: Color = Color::Rgb(60, 60, 70);

pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(input_height(app, area.width)),
            Constraint::Length(1),
        ])
        .split(area);

    draw_messages(frame, app, chunks[0]);
    draw_input(frame, app, chunks[1]);
    draw_status(frame, app, chunks[2]);
}

fn input_height(app: &App, width: u16) -> u16 {
    let lines = app.input.lines().count().max(1) as u16;
    let wrapped = (app.input.len() as u16 / width.max(1)).saturating_add(1);
    (lines.max(wrapped) + 2).clamp(3, 8)
}

fn draw_messages(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let title = format!(
        " ask · {} · {}{} ",
        app.cfg.model,
        app.cfg.host_label(),
        app.usage_label()
            .map(|u| format!(" · {u}"))
            .unwrap_or_default()
    );

    let block = Block::default()
        .title(Span::styled(title, Style::default().fg(ACCENT)))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BG_BORDER));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let width = inner.width.max(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    if app.messages.is_empty() && !app.streaming {
        lines.extend(welcome_lines(app));
    }

    for msg in &app.messages {
        match msg.role {
            Role::User => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "You",
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" · ", Style::default().fg(DIM)),
                ]));
                for line in msg.content.lines() {
                    lines.push(Line::from(Span::raw(line.to_string())));
                }
                lines.push(Line::from(""));
            }
            Role::Assistant => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "Assistant",
                        Style::default()
                            .fg(Color::Rgb(160, 200, 160))
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" · ", Style::default().fg(DIM)),
                ]));
                lines.extend(render_markdown(&msg.content, width.saturating_sub(2)));
                lines.push(Line::from(""));
            }
            Role::System => {
                lines.push(Line::from(Span::styled(
                    msg.content.clone(),
                    Style::default().fg(DIM),
                )));
                lines.push(Line::from(""));
            }
            Role::Error => {
                lines.push(Line::from(Span::styled(
                    "╭─ error",
                    Style::default().fg(ERR),
                )));
                for line in msg.content.lines() {
                    lines.push(Line::from(Span::styled(
                        format!("│ {line}"),
                        Style::default().fg(ERR),
                    )));
                }
                if let Some(hint) = &msg.hint {
                    lines.push(Line::from(Span::styled(
                        format!("│ hint: {hint}"),
                        Style::default().fg(DIM),
                    )));
                }
                lines.push(Line::from(Span::styled("╰─", Style::default().fg(ERR))));
                lines.push(Line::from(""));
            }
        }
    }

    if app.streaming {
        if app.stream_buf.is_empty() {
            let frame_ch = SPINNER_FRAMES[app.spinner_idx % SPINNER_FRAMES.len()];
            lines.push(Line::from(vec![Span::styled(
                format!("{frame_ch} Thinking…"),
                Style::default().fg(ACCENT),
            )]));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    "Assistant",
                    Style::default()
                        .fg(Color::Rgb(160, 200, 160))
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" · ", Style::default().fg(DIM)),
            ]));
            lines.extend(render_markdown(&app.stream_buf, width.saturating_sub(2)));
        }
    }

    let total = lines.len();
    let visible = inner.height as usize;
    let max_scroll = total.saturating_sub(visible);
    let scroll = app.scroll.min(max_scroll);
    let start = if app.follow_bottom {
        max_scroll
    } else {
        scroll
    };
    let end = (start + visible).min(total);
    let view = if start < end {
        lines[start..end].to_vec()
    } else {
        Vec::new()
    };

    let para = Paragraph::new(view).wrap(Wrap { trim: false });
    frame.render_widget(para, inner);
}

fn welcome_lines(app: &App) -> Vec<Line<'static>> {
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| ".".into());
    vec![
        Line::from(""),
        Line::from(Span::styled(
            "  ask",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("  model  {}", app.cfg.model),
            Style::default().fg(DIM),
        )),
        Line::from(Span::styled(
            format!("  cwd    {cwd}"),
            Style::default().fg(DIM),
        )),
        Line::from(""),
        Line::from(Span::styled("  tips", Style::default().fg(DIM))),
        Line::from(Span::raw("  · /help — commands")),
        Line::from(Span::raw("  · Ctrl+C — cancel / quit")),
        Line::from(Span::raw("  · Shift+Enter — newline")),
        Line::from(Span::raw("  · cat file | ask \"what's wrong?\"")),
        Line::from(""),
    ]
}

fn draw_input(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let hint = autocomplete_slash(app.input.trim())
        .map(|c| format!("  {c}"))
        .unwrap_or_default();

    let title = if hint.is_empty() {
        " message ".to_string()
    } else {
        format!(" message · tab: {hint} ")
    };

    let block = Block::default()
        .title(Span::styled(title, Style::default().fg(DIM)))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BG_BORDER));

    let display = if app.input.is_empty() {
        Paragraph::new(Span::styled("Ask anything…", Style::default().fg(DIM)))
    } else {
        Paragraph::new(app.input.as_str())
    }
    .block(block);

    frame.render_widget(display, area);
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let left = if app.streaming {
        let f = SPINNER_FRAMES[app.spinner_idx % SPINNER_FRAMES.len()];
        format!(" {f} streaming")
    } else if app.ctrl_c_armed {
        " Ctrl+C again to quit".into()
    } else {
        " Enter send · Shift+Enter newline · /help".into()
    };

    let para = Paragraph::new(Line::from(Span::styled(left, Style::default().fg(DIM))));
    frame.render_widget(para, area);
}
