//! `vendetta owner`: what agents may do in the owner's place
//! (`[owner] agents_may`), and the owner's confirm of it.

use anyhow::{Context, Result};
use vendetta_protocol::Client;
use vendetta_protocol::rpc::owner::{OwnerAgents, OwnerAgentsConfirm, OwnerAgentsState};

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// [owner] agents_may: as configured, confirmed, in force, and waiting for you
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Confirm [owner] agents_may as it stands: agents may then call those in your place
    Confirm,
}

fn worker() -> Result<Client> {
    let socket = vendetta_protocol::socket_path()?;
    Client::connect(&socket, "cli")
        .context("The Vendetta worker is not running; start it with `vendetta notify start`")
}

fn list(names: &[String]) -> String {
    if names.is_empty() {
        "nothing".to_owned()
    } else {
        names.join(", ")
    }
}

fn print(state: &OwnerAgentsState) {
    println!("in force   {}", list(&state.effective));
    println!("waiting    {}", list(&state.pending));
    println!("configured {}", list(&state.configured));
    println!("may name   {}", list(&state.delegable));
}

pub fn run(command: Command) -> Result<()> {
    let client = worker()?;
    match command {
        Command::Status { json } => {
            let state = client.request(&OwnerAgents {})?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else {
                print(&state);
            }
        }
        Command::Confirm => {
            let shown = client.request(&OwnerAgents {})?.configured;
            println!("Agents may call in your place: {}", list(&shown));
            let state = client.request(&OwnerAgentsConfirm { agents_may: shown })?;
            print(&state);
        }
    }
    Ok(())
}
