use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use vendetta_chat_router::plugin::{self, RecoveryCommand};
use vendetta_discord::PLUGIN;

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
    vendetta_protocol::run_main("Error", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Recovery { command }) => plugin::recover(PLUGIN, command),
        None => plugin::run(
            PLUGIN,
            cli.config,
            vendetta_discord::validate,
            |_| None,
            vendetta_discord::start,
        ),
    }
}
