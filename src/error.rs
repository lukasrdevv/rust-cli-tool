use thiserror::Error;

/// Application errors with user-friendly messages (never include secrets).
#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Message(String),

    #[error("Not configured yet. Run `ask config` to set up your API.")]
    NotConfigured,

    #[error("Invalid token. Run `ask config` to update your API key.")]
    InvalidToken,

    #[error("API error ({status}): {message}")]
    Api { status: u16, message: String },

    #[error("Network error: {0}")]
    Network(String),

    #[error("File too large ({size} bytes). Max is {max} bytes.")]
    FileTooLarge { size: u64, max: u64 },

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

impl AppError {
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            Self::NotConfigured | Self::InvalidToken => Some("Run `ask config` to fix this."),
            Self::Network(_) => Some("Check your connection and API base URL."),
            Self::FileTooLarge { .. } => Some("Pass a smaller file or summarize it first."),
            _ => None,
        }
    }
}

/// Redact a secret from a string for logs/errors.
pub fn redact(haystack: &str, secret: &str) -> String {
    if secret.is_empty() {
        return haystack.to_string();
    }
    haystack.replace(secret, "***")
}
