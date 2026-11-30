use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Result of handling a key in the multiline input box.
#[derive(Debug, Clone)]
pub enum InputAction {
    None,
    Send,
    Cancel,
    Quit,
    ClearInput,
    ClearChat,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    InsertNewline,
    Char(char),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    TabComplete,
}

pub fn map_key(key: KeyEvent, streaming: bool, ctrl_c_armed: bool) -> InputAction {
    match key.code {
        KeyCode::Enter
            if key.modifiers.contains(KeyModifiers::SHIFT)
                || key.modifiers.contains(KeyModifiers::ALT) =>
        {
            InputAction::InsertNewline
        }
        KeyCode::Enter => InputAction::Send,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if streaming {
                InputAction::Cancel
            } else if ctrl_c_armed {
                InputAction::Quit
            } else {
                InputAction::Cancel
            }
        }
        KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            InputAction::ClearChat
        }
        KeyCode::Esc => InputAction::ClearInput,
        KeyCode::PageUp => InputAction::PageUp,
        KeyCode::PageDown => InputAction::PageDown,
        KeyCode::Up if key.modifiers.contains(KeyModifiers::CONTROL) => InputAction::ScrollUp,
        KeyCode::Down if key.modifiers.contains(KeyModifiers::CONTROL) => InputAction::ScrollDown,
        KeyCode::Backspace => InputAction::Backspace,
        KeyCode::Delete => InputAction::Delete,
        KeyCode::Left => InputAction::Left,
        KeyCode::Right => InputAction::Right,
        KeyCode::Home => InputAction::Home,
        KeyCode::End => InputAction::End,
        KeyCode::Tab => InputAction::TabComplete,
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            InputAction::Char(c)
        }
        _ => InputAction::None,
    }
}

/// Slash-command names for autocomplete hints.
pub const SLASH_COMMANDS: &[&str] = &[
    "/help", "/clear", "/model", "/config", "/copy", "/save", "/exit",
];

pub fn autocomplete_slash(input: &str) -> Option<&'static str> {
    if !input.starts_with('/') || input.contains(' ') {
        return None;
    }
    SLASH_COMMANDS
        .iter()
        .find(|cmd| cmd.starts_with(input) && **cmd != input)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_complete() {
        assert_eq!(autocomplete_slash("/he"), Some("/help"));
        assert_eq!(autocomplete_slash("/help"), None);
        assert_eq!(autocomplete_slash("hello"), None);
    }
}
