use once_cell::sync::Lazy;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Style as SynStyle, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

static SYNTAX_SET: Lazy<SyntaxSet> = Lazy::new(SyntaxSet::load_defaults_newlines);
static THEME_SET: Lazy<ThemeSet> = Lazy::new(ThemeSet::load_defaults);

const ACCENT: Color = Color::Rgb(100, 180, 255);
const DIM: Color = Color::Rgb(120, 120, 130);
const CODE_BG: Color = Color::Rgb(30, 32, 40);
const HEADING: Color = Color::Rgb(220, 220, 230);

/// Render markdown into ratatui lines with basic styling and syntect code blocks.
pub fn render_markdown(md: &str, width: usize) -> Vec<Line<'static>> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);

    let parser = Parser::new_ext(md, options);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut style_stack: Vec<Style> = vec![Style::default()];
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();
    let mut list_depth: usize = 0;
    let mut ordered_index: Vec<u64> = Vec::new();

    let flush_line = |current: &mut Vec<Span<'static>>, lines: &mut Vec<Line<'static>>| {
        if current.is_empty() {
            lines.push(Line::from(""));
        } else {
            lines.push(Line::from(std::mem::take(current)));
        }
    };

    for event in parser {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                style_stack.push(Style::default().fg(HEADING).add_modifier(Modifier::BOLD));
            }
            Event::End(TagEnd::Heading(_)) => {
                style_stack.pop();
                flush_line(&mut current, &mut lines);
                lines.push(Line::from(""));
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                flush_line(&mut current, &mut lines);
                lines.push(Line::from(""));
            }
            Event::Start(Tag::Emphasis) => {
                let s = style_stack.last().copied().unwrap_or_default();
                style_stack.push(s.add_modifier(Modifier::ITALIC));
            }
            Event::End(TagEnd::Emphasis) => {
                style_stack.pop();
            }
            Event::Start(Tag::Strong) => {
                let s = style_stack.last().copied().unwrap_or_default();
                style_stack.push(s.add_modifier(Modifier::BOLD));
            }
            Event::End(TagEnd::Strong) => {
                style_stack.pop();
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code_block = true;
                code_buf.clear();
                code_lang = match kind {
                    CodeBlockKind::Fenced(lang) => lang.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                let highlighted = highlight_code(&code_buf, &code_lang);
                for line in highlighted {
                    lines.push(line);
                }
                lines.push(Line::from(""));
                code_buf.clear();
            }
            Event::Start(Tag::List(start)) => {
                list_depth += 1;
                ordered_index.push(start.unwrap_or(1));
            }
            Event::End(TagEnd::List(_)) => {
                list_depth = list_depth.saturating_sub(1);
                ordered_index.pop();
                lines.push(Line::from(""));
            }
            Event::Start(Tag::Item) => {
                let indent = "  ".repeat(list_depth.saturating_sub(1));
                let bullet = if let Some(idx) = ordered_index.last_mut() {
                    let b = format!("{indent}{idx}. ");
                    *idx += 1;
                    b
                } else {
                    format!("{indent}• ")
                };
                current.push(Span::styled(bullet, Style::default().fg(ACCENT)));
            }
            Event::End(TagEnd::Item) => {
                flush_line(&mut current, &mut lines);
            }
            Event::Text(text) => {
                if in_code_block {
                    code_buf.push_str(&text);
                } else {
                    let style = style_stack.last().copied().unwrap_or_default();
                    push_wrapped(&mut current, &mut lines, &text, style, width);
                }
            }
            Event::Code(code) => {
                let style = Style::default().fg(ACCENT).bg(CODE_BG);
                current.push(Span::styled(format!(" {code} "), style));
            }
            Event::SoftBreak => {
                current.push(Span::raw(" "));
            }
            Event::HardBreak => {
                flush_line(&mut current, &mut lines);
            }
            Event::Rule => {
                flush_line(&mut current, &mut lines);
                lines.push(Line::from(Span::styled(
                    "─".repeat(width.min(40)),
                    Style::default().fg(DIM),
                )));
                lines.push(Line::from(""));
            }
            _ => {}
        }
    }

    if !current.is_empty() {
        flush_line(&mut current, &mut lines);
    }

    // Trim trailing blank lines
    while lines
        .last()
        .is_some_and(|l| l.spans.is_empty() || l.spans.iter().all(|s| s.content.trim().is_empty()))
    {
        lines.pop();
    }

    lines
}

fn push_wrapped(
    current: &mut Vec<Span<'static>>,
    lines: &mut Vec<Line<'static>>,
    text: &str,
    style: Style,
    width: usize,
) {
    let w = width.max(20);
    // Simple append; wrapping handled loosely by paragraph width in UI
    let remaining = w.saturating_sub(span_width(current));
    if text.chars().count() <= remaining {
        current.push(Span::styled(text.to_string(), style));
        return;
    }
    let wrapped = textwrap::wrap(text, w);
    for (i, part) in wrapped.iter().enumerate() {
        if (i > 0 || span_width(current) >= w) && !current.is_empty() {
            lines.push(Line::from(std::mem::take(current)));
        }
        current.push(Span::styled(part.to_string(), style));
    }
}

fn span_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
        .sum()
}

fn highlight_code(code: &str, lang: &str) -> Vec<Line<'static>> {
    let ss = &*SYNTAX_SET;
    let theme = &THEME_SET.themes["base16-ocean.dark"];
    let syntax = ss
        .find_syntax_by_token(lang)
        .or_else(|| ss.find_syntax_by_extension(lang))
        .unwrap_or_else(|| ss.find_syntax_plain_text());

    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();

    // Header
    let label = if lang.is_empty() { "code" } else { lang };
    out.push(Line::from(Span::styled(
        format!(" ┌─ {label} "),
        Style::default().fg(DIM),
    )));

    for line in LinesWithEndings::from(code) {
        let ranges = highlighter
            .highlight_line(line, ss)
            .unwrap_or_else(|_| vec![(SynStyle::default(), line)]);
        let spans: Vec<Span<'static>> =
            std::iter::once(Span::styled(" │ ".to_string(), Style::default().fg(DIM)))
                .chain(ranges.into_iter().map(|(sty, text)| {
                    Span::styled(
                        text.trim_end_matches('\n').to_string(),
                        syntect_to_ratatui(sty),
                    )
                }))
                .collect();
        out.push(Line::from(spans));
    }

    out.push(Line::from(Span::styled(
        " └─".to_string(),
        Style::default().fg(DIM),
    )));
    out
}

fn syntect_to_ratatui(style: SynStyle) -> Style {
    let fg = style.foreground;
    Style::default().fg(Color::Rgb(fg.r, fg.g, fg.b))
}

/// Extract the last fenced code block from markdown text.
pub fn last_code_block(md: &str) -> Option<String> {
    let options = Options::empty();
    let parser = Parser::new_ext(md, options);
    let mut blocks: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut buf = String::new();

    for event in parser {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                in_code = true;
                buf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                blocks.push(buf.clone());
            }
            Event::Text(t) if in_code => buf.push_str(&t),
            _ => {}
        }
    }
    blocks.pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_heading_and_code() {
        let md = "# Hello\n\nUse this:\n\n```rust\nfn main() {}\n```\n";
        let lines = render_markdown(md, 80);
        assert!(!lines.is_empty());
        let flat: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect::<Vec<_>>()
            .join("");
        assert!(flat.contains("Hello") || flat.contains("main"));
    }

    #[test]
    fn extracts_last_code_block() {
        let md = "```js\n1\n```\n\n```rust\nlet x = 1;\n```";
        let block = last_code_block(md).unwrap();
        assert!(block.contains("let x"));
    }

    #[test]
    fn bold_and_inline_code() {
        let md = "This is **bold** and `inline`.";
        let lines = render_markdown(md, 80);
        assert!(!lines.is_empty());
    }
}
