//! `vendetta owner`: what agents may do in the owner's place
//! (`[owner] agents_may`), and the owner's confirm of it.

use super::delegated::{NEVER, does};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use vendetta_protocol::Client;
use vendetta_protocol::rpc::owner::{OwnerAgents, OwnerAgentsConfirm, OwnerAgentsState};
use vendetta_protocol::secrets::{self as wire, ConfirmSubject, SecretConfirmArgs};

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// [owner] agents_may: what each name lets agents do, what is in force, and what waits for you
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Review and confirm [owner] agents_may as it stands. From an agent, asks the owner on
    /// a card in its chat; exits 75 with the request while they have not answered.
    Confirm {
        /// Confirm without asking, after reviewing `vendetta owner status`.
        #[arg(long)]
        yes: bool,
        /// An agent's: seconds to wait for the owner (90 by default, at most 600).
        #[arg(long, value_name = "SECONDS")]
        wait: Option<u64>,
        /// An agent's: pick up the answer to a request an earlier run printed.
        #[arg(long, value_name = "ID")]
        request: Option<String>,
        #[arg(long)]
        json: bool,
    },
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

/// What the owner reads before confirming: each name and what it lets agents
/// do, which are new since the last confirm, which were taken out, and what
/// agents never do.
pub(crate) fn text(state: &OwnerAgentsState) -> String {
    let mut out = String::new();
    if state.configured.is_empty() {
        out.push_str("[owner] agents_may names nothing: agents do nothing in your place.\n");
    } else {
        out.push_str("[owner] agents_may lets agents, in your place:\n");
        let width = state.configured.iter().map(String::len).max().unwrap_or(0);
        for name in &state.configured {
            let mark = if state.pending.contains(name) {
                "new, waits for you"
            } else {
                "in force"
            };
            out.push_str(&format!("  {name:<width$}  {}  ({mark})\n", does(name)));
        }
    }
    let removed: Vec<String> = state
        .confirmed
        .iter()
        .filter(|name| !state.configured.contains(name))
        .cloned()
        .collect();
    if !removed.is_empty() {
        out.push_str(&format!(
            "Taken out since your last confirm, no longer allowed: {}\n",
            removed.join(", ")
        ));
    }
    out.push_str(&format!("Agents never {NEVER}.\n"));
    let unnamed: Vec<String> = state
        .delegable
        .iter()
        .filter(|name| !state.configured.contains(name))
        .cloned()
        .collect();
    if !unnamed.is_empty() {
        out.push_str(&format!("It may also name: {}\n", unnamed.join(", ")));
    }
    out
}

/// Whether to confirm: `--yes`, or the owner's y at a terminal.
fn asked() -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("Confirm from a terminal, or with --yes after reviewing `vendetta owner status`");
    }
    print!("Confirm? [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

pub fn run(command: Command) -> Result<()> {
    let client = worker()?;
    match command {
        Command::Status { json } => {
            let state = client.request(&OwnerAgents {})?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else {
                print!("{}", text(&state));
                if !state.pending.is_empty() {
                    println!(
                        "Waiting for you: {}. Confirm with `vendetta owner confirm`.",
                        list(&state.pending)
                    );
                }
            }
        }
        Command::Confirm {
            yes,
            wait,
            request,
            json,
        } => {
            let state = client.request(&OwnerAgents {})?;
            if state.pending.is_empty() && request.is_none() {
                if !json {
                    print!("{}", text(&state));
                    println!("Nothing waits for your confirmation.");
                }
                return Ok(());
            }
            if !json && request.is_none() {
                print!("{}", text(&state));
            }
            // An agent: the owner confirms on a card in its chat. Anyone else
            // is refused `secret_confirm`, which is for agents alone.
            let probe = SecretConfirmArgs {
                subject: ConfirmSubject::OwnerAgents,
                wait_ms: Some(0),
                request: request.clone(),
            };
            match client.call(wire::SECRET_CONFIRM, serde_json::to_value(&probe)?) {
                Err(error) if format!("{error:#}").contains("owner_only") => {}
                _ => {
                    return vendetta_secrets::cli::confirm_as_agent(
                        ConfirmSubject::OwnerAgents,
                        wait,
                        request,
                        json,
                    );
                }
            }
            if !yes && !asked()? {
                println!("Not confirmed.");
                return Ok(());
            }
            let state = client.request(&OwnerAgentsConfirm {
                agents_may: state.configured,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else {
                println!("Confirmed. In force: {}.", list(&state.effective));
            }
        }
    }
    Ok(())
}
