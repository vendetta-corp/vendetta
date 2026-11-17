use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use vendetta_chat_router::plugin::{self, RecoveryCommand};
use vendetta_discord::{PLUGIN, Settings};

#[derive(Parser)]
#[command(
    name = "vendetta-discord",
    bin_name = "vendetta discord",
    version,
    about = "Discord for Vendetta agents; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect or retire exact Discord fences offline, without replay.
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
}

fn main() {
    vendetta_protocol::few_arenas();
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Recovery { command }) => plugin::recover(PLUGIN, command),
        None => {
            let loaded = plugin::load::<Settings>(cli.config, PLUGIN)?;
            let settings = loaded
                .settings
                .context("Configure [plugins.discord] before starting it")?;
            vendetta_discord::validate(&settings, &loaded.master)?;
            plugin::serve(PLUGIN, None, |serving| {
                vendetta_discord::start(settings, loaded.master, serving).map(Some)
            })
        }
    }
}
