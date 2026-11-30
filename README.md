# ask

A calm, keyboard-first terminal AI helper. Ask questions, explain code, generate small snippets — with streaming replies, Markdown rendering, and OpenAI-compatible providers.

```
┌─ ask · gpt-4o-mini · api.openai.com · 1.2k tok ─┐
│ You · how do I reverse a Vec in Rust?             │
│                                                   │
│ Assistant ·                                       │
│ Use `.into_iter().rev().collect()`:               │
│  ┌─ rust                                          │
│  │ let v: Vec<_> = v.into_iter().rev().collect(); │
│  └─                                               │
├───────────────────────────────────────────────────┤
│ Ask anything…                                     │
│ Enter send · Shift+Enter newline · /help          │
└───────────────────────────────────────────────────┘
```

## Install

```bash
cargo install --path .
# or from a release binary (see GitHub Releases)
```

Requires a Rust toolchain (1.85+ recommended). On Windows, **Windows Terminal** is the best experience.

## First run

```bash
ask
```

On first launch (or via `ask config`), a short wizard asks for:

1. **API base URL** — default `https://api.openai.com/v1`
2. **API token** — masked input, stored in the OS keychain
3. **Model** — listed from `GET /models` when possible, otherwise free text
4. A **test request** — success or a clear error before saving

## Usage

```bash
# Interactive chat (TUI)
ask

# One-shot
ask "how do I reverse a Vec in Rust?"

# Explain a file (refuses files over ~100 KB)
ask explain src/main.rs
ask -f src/main.rs "what does this do?"

# Pipe stdin
Get-Content error.log | ask "what's wrong here?"   # PowerShell
cat error.log | ask "what's wrong here?"            # Unix

# Clean output for scripts
ask --plain --no-color "summarize this idea: …"
```

## Keybindings

| Key | Action |
|-----|--------|
| `Enter` | Send |
| `Shift+Enter` / `Alt+Enter` | Newline |
| `Ctrl+C` | Cancel streaming; press again to quit |
| `Esc` | Clear input |
| `Ctrl+L` | Clear conversation |
| `PageUp` / `PageDown` | Scroll |
| `Tab` | Complete `/` slash command |

### Slash commands

`/help` · `/clear` · `/model [id]` · `/config` · `/copy` · `/save [path]` · `/exit`

## Security

- The API token is stored in the **OS keychain** (`keyring` crate): Windows Credential Manager, macOS Keychain, or Linux Secret Service.
- Non-secret settings (base URL, model, theme, system prompt) live in a TOML file under the platform config dir (`directories` crate), e.g. `%APPDATA%\ask\ask\config.toml` on Windows.
- The token is **never** written to the config file, logs, or error messages. Debug output redacts it.
- Fallback: set `ASK_API_KEY` if no keychain is available (you'll see a warning).

## OpenAI-compatible providers

Any endpoint that speaks the OpenAI Chat Completions + Models API works. Examples:

| Provider | Base URL |
|----------|----------|
| OpenAI | `https://api.openai.com/v1` |
| OpenRouter | `https://openrouter.ai/api/v1` |
| Groq | `https://api.groq.com/openai/v1` |
| Ollama (local) | `http://127.0.0.1:11434/v1` |
| Azure OpenAI | your resource `/openai/deployments/...` style URL (if compatible) |

Point the wizard at the base URL, paste the provider token, pick a model.

## Config

Override the default system prompt and other fields in `config.toml`:

```toml
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
theme = "calm"
system_prompt = "You are a concise coding assistant…"
```

## Development

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

CI runs on Windows, Ubuntu, and macOS. Tag `v*` to build release binaries.

## License

MIT
