use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use ask::config::{self as cfg};
use ask::error::redact;
use ask::{oneshot, tui};

#[derive(Parser, Debug)]
#[command(
    name = "ask",
    version,
    about = "A calm terminal AI helper — questions, code explain, snippets",
    long_about = None
)]
struct Cli {
    /// Prompt (one-shot). If omitted, opens interactive chat.
    prompt: Option<String>,

    /// Explain a source file
    #[arg(long, short = 'f', value_name = "PATH")]
    file: Option<PathBuf>,

    /// Disable ANSI colors
    #[arg(long)]
    no_color: bool,

    /// Plain text output (no styling)
    #[arg(long)]
    plain: bool,

    /// Enable debug logs (token redacted). Also: RUST_LOG=ask=debug
    #[arg(long)]
    debug: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the setup wizard (API URL, token, model)
    Config,
    /// Explain a file
    Explain {
        path: PathBuf,
        #[arg(long)]
        no_color: bool,
        #[arg(long)]
        plain: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing(cli.debug);

    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            print_error(&e);
            ExitCode::FAILURE
        }
    }
}

fn init_tracing(debug: bool) {
    let filter = if debug {
        EnvFilter::new("ask=debug")
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"))
    };
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    if let Some(Commands::Config) = &cli.command {
        return cfg::run_wizard().await;
    }

    let config_file = cfg::config_path()?;
    if cfg::load_config(&config_file)?.is_none()
        && cli.command.is_none()
        && cli.prompt.is_none()
        && cli.file.is_none()
        && std::io::stdin().is_terminal()
    {
        println!("Welcome to ask — let's set things up.\n");
        cfg::run_wizard().await?;
    }

    let (config, token) = cfg::load_runtime()?;

    if let Some(Commands::Explain {
        path,
        no_color,
        plain,
    }) = cli.command
    {
        return oneshot::explain(
            &config,
            &token,
            &path,
            oneshot::OneshotOpts {
                plain: plain || cli.plain,
                no_color: no_color || cli.no_color,
            },
        )
        .await;
    }

    let opts = oneshot::OneshotOpts {
        plain: cli.plain,
        no_color: cli.no_color,
    };

    if let Some(path) = cli.file {
        let prompt = cli.prompt.unwrap_or_default();
        return oneshot::run(&config, &token, &prompt, Some(&path), opts).await;
    }

    if let Some(prompt) = cli.prompt {
        return oneshot::run(&config, &token, &prompt, None, opts).await;
    }

    tui::run_tui(config, token).await
}

fn print_error(err: &anyhow::Error) {
    let mut msg = err.to_string();
    if let Ok(t) = std::env::var(cfg::ENV_API_KEY) {
        msg = redact(&msg, &t);
    }
    eprintln!();
    eprintln!("  ╭─ error");
    for line in msg.lines() {
        eprintln!("  │ {line}");
    }
    let hint = if msg.contains("Not configured") || msg.contains("token") || msg.contains("Token") {
        Some("Run `ask config`")
    } else if msg.contains("too large") {
        Some("Pass a smaller file")
    } else {
        None
    };
    if let Some(h) = hint {
        eprintln!("  │ hint: {h}");
    }
    eprintln!("  ╰─");
    eprintln!();
}
