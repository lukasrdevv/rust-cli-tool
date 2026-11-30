use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use inquire::{Confirm, Password, PasswordDisplayMode, Select, Text};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::client::ApiClient;
use crate::error::redact;

pub const SERVICE_NAME: &str = "ask-cli";
pub const KEYRING_USER: &str = "api-token";
pub const ENV_API_KEY: &str = "ASK_API_KEY";
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_SYSTEM_PROMPT: &str = "\
You are a concise coding assistant for the terminal. Prefer short answers and \
runnable snippets. Skip fluff. When showing code, use fenced blocks with a language tag.";

/// Non-secret settings stored on disk as TOML.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
}

fn default_theme() -> String {
    "calm".into()
}

fn default_system_prompt() -> String {
    DEFAULT_SYSTEM_PROMPT.into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            model: DEFAULT_MODEL.into(),
            theme: default_theme(),
            system_prompt: default_system_prompt(),
        }
    }
}

impl Config {
    pub fn host_label(&self) -> String {
        url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.base_url.clone())
    }
}

/// Abstraction over OS keychain so tests can mock storage.
pub trait TokenStore: Send + Sync {
    fn get(&self) -> Result<Option<String>>;
    fn set(&self, token: &str) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// Real OS keychain via the `keyring` crate.
pub struct KeyringStore;

impl TokenStore for KeyringStore {
    fn get(&self) -> Result<Option<String>> {
        match keyring::Entry::new(SERVICE_NAME, KEYRING_USER) {
            Ok(entry) => match entry.get_password() {
                Ok(p) => Ok(Some(p)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(anyhow::anyhow!("keychain read failed: {e}")),
            },
            Err(e) => Err(anyhow::anyhow!("keychain unavailable: {e}")),
        }
    }

    fn set(&self, token: &str) -> Result<()> {
        let entry = keyring::Entry::new(SERVICE_NAME, KEYRING_USER)
            .map_err(|e| anyhow::anyhow!("keychain unavailable: {e}"))?;
        entry
            .set_password(token)
            .map_err(|e| anyhow::anyhow!("keychain write failed: {e}"))?;
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        let entry = keyring::Entry::new(SERVICE_NAME, KEYRING_USER)
            .map_err(|e| anyhow::anyhow!("keychain unavailable: {e}"))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(anyhow::anyhow!("keychain delete failed: {e}")),
        }
    }
}

/// In-memory store for unit tests.
#[derive(Default)]
pub struct MemoryStore {
    pub token: std::sync::Mutex<Option<String>>,
}

impl TokenStore for MemoryStore {
    fn get(&self) -> Result<Option<String>> {
        Ok(self.token.lock().expect("lock").clone())
    }

    fn set(&self, token: &str) -> Result<()> {
        *self.token.lock().expect("lock") = Some(token.to_string());
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        *self.token.lock().expect("lock") = None;
        Ok(())
    }
}

pub fn project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from("dev", "ask", "ask").context("could not resolve platform config directory")
}

pub fn config_path() -> Result<PathBuf> {
    Ok(project_dirs()?.config_dir().join("config.toml"))
}

pub fn load_config(path: &Path) -> Result<Option<Config>> {
    if !path.exists() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let cfg: Config = toml::from_str(&text).context("invalid config.toml")?;
    debug!(base_url = %cfg.base_url, model = %cfg.model, "loaded config");
    Ok(Some(cfg))
}

pub fn save_config(path: &Path, cfg: &Config) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let text = toml::to_string_pretty(cfg).context("serialize config")?;
    fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

/// Resolve the API token: keychain first, then `ASK_API_KEY`.
pub fn resolve_token(store: &dyn TokenStore) -> Result<(String, bool)> {
    match store.get() {
        Ok(Some(token)) if !token.is_empty() => return Ok((token, false)),
        Ok(_) => {}
        Err(e) => {
            warn!("keychain unavailable: {e}; trying {ENV_API_KEY}");
        }
    }

    if let Ok(token) = std::env::var(ENV_API_KEY)
        && !token.is_empty()
    {
        eprintln!(
            "warning: using {ENV_API_KEY} (keychain unavailable or empty). \
             Prefer storing the token via `ask config`."
        );
        return Ok((token, true));
    }

    Err(anyhow::anyhow!(
        "No API token found. Run `ask config` or set {ENV_API_KEY}."
    ))
}

/// Load config + token, or return a clear not-configured error.
pub fn load_runtime() -> Result<(Config, String)> {
    let path = config_path()?;
    let cfg = load_config(&path)?.ok_or_else(|| {
        anyhow::anyhow!("Not configured yet. Run `ask config` to set up your API.")
    })?;
    let store = KeyringStore;
    let (token, _) = resolve_token(&store)?;
    Ok((cfg, token))
}

/// Interactive first-run / `ask config` wizard.
pub async fn run_wizard() -> Result<()> {
    println!("ask — setup\n");

    let path = config_path()?;
    let existing = load_config(&path)?.unwrap_or_default();

    let base_url = Text::new("API base URL:")
        .with_default(&existing.base_url)
        .with_help_message("OpenAI-compatible endpoint (OpenRouter, Groq, Ollama, …)")
        .prompt()?;

    let token = Password::new("API token:")
        .with_display_mode(PasswordDisplayMode::Masked)
        .with_help_message("Stored in the OS keychain; never written to disk")
        .without_confirmation()
        .prompt()?;

    if token.trim().is_empty() {
        anyhow::bail!("API token cannot be empty");
    }

    let client = ApiClient::new(&base_url, &token);

    let model = match client.list_models().await {
        Ok(models) if !models.is_empty() => {
            let options: Vec<String> = models;
            let default_idx = options
                .iter()
                .position(|m| m == &existing.model)
                .unwrap_or(0);
            Select::new("Model:", options)
                .with_starting_cursor(default_idx)
                .prompt()?
        }
        Ok(_) | Err(_) => {
            println!("(could not list models — enter a model id manually)");
            Text::new("Model:").with_default(&existing.model).prompt()?
        }
    };

    print!("Testing connection… ");
    match client.test_chat(&model).await {
        Ok(()) => println!("ok"),
        Err(e) => {
            let msg = redact(&e.to_string(), &token);
            println!("failed");
            eprintln!("\n  {msg}");
            eprintln!("  Hint: check the base URL, token, and model, then try again.\n");
            let retry = Confirm::new("Save anyway?").with_default(false).prompt()?;
            if !retry {
                anyhow::bail!("setup cancelled");
            }
        }
    }

    let cfg = Config {
        base_url: base_url.trim_end_matches('/').to_string(),
        model,
        theme: existing.theme,
        system_prompt: existing.system_prompt,
    };

    match KeyringStore.set(&token) {
        Ok(()) => {}
        Err(e) => {
            eprintln!(
                "warning: could not store token in keychain ({e}). \
                 Set {ENV_API_KEY} in your environment instead."
            );
        }
    }

    save_config(&path, &cfg)?;
    println!(
        "\nSaved config to {}\nModel: {}\nHost:  {}\n",
        path.display(),
        cfg.model,
        cfg.host_label()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let cfg = Config {
            base_url: "http://localhost:11434/v1".into(),
            model: "llama3".into(),
            theme: "calm".into(),
            system_prompt: "be brief".into(),
        };
        save_config(&path, &cfg).unwrap();
        let loaded = load_config(&path).unwrap().unwrap();
        assert_eq!(loaded.base_url, cfg.base_url);
        assert_eq!(loaded.model, cfg.model);
        assert_eq!(loaded.system_prompt, "be brief");
    }

    #[test]
    fn memory_store_token() {
        let store = MemoryStore::default();
        assert!(store.get().unwrap().is_none());
        store.set("secret-token").unwrap();
        assert_eq!(store.get().unwrap().as_deref(), Some("secret-token"));
        store.delete().unwrap();
        assert!(store.get().unwrap().is_none());
    }

    #[test]
    fn resolve_token_prefers_keychain() {
        let store = MemoryStore::default();
        store.set("from-keychain").unwrap();
        // Ensure env doesn't win when keychain has a value
        let (token, from_env) = resolve_token(&store).unwrap();
        assert_eq!(token, "from-keychain");
        assert!(!from_env);
    }

    #[test]
    fn config_defaults_deserialize() {
        let raw = r#"
base_url = "https://api.openai.com/v1"
model = "gpt-4o"
"#;
        let cfg: Config = toml::from_str(raw).unwrap();
        assert_eq!(cfg.theme, "calm");
        assert!(!cfg.system_prompt.is_empty());
    }
}
