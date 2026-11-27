use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use vendetta_chat_router::plugin::{self, RecoveryCommand};
use vendetta_telegram::PLUGIN;

#[derive(Parser)]
#[command(
    name = "vendetta-telegram",
    bin_name = "vendetta telegram",
    version,
    about = "Telegram for Vendetta agents; started by the notification worker"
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
    /// Inspect or retire exact Telegram fences offline, without replay.
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
}

fn main() {
    vendetta_protocol::few_arenas();
    vendetta_protocol::run_main("Error", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Recovery { command }) => plugin::recover(PLUGIN, command),
        None => plugin::run(
            PLUGIN,
            cli.config,
            vendetta_telegram::validate,
            |_| None,
            vendetta_telegram::start,
        ),
    }
}
