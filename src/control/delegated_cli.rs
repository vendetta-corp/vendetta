//! `vendetta owner`: what agents may do in the owner's place
//! (`[owner] agents_may`), the coordinator's shared launch settings that
//! wait, and the owner's confirm of both.

use super::delegated::{NEVER, does};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use vendetta_protocol::rpc::owner::{OwnerAgents, OwnerAgentsConfirm, OwnerAgentsState};
use vendetta_protocol::secrets::{self as wire, ConfirmSubject, SecretConfirmArgs};
use vendetta_protocol_rt::Client;

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// [owner] agents_may: what each name lets agents do, what is in force, and what waits for
    /// you, changed shared launch settings included
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Review and confirm [owner] agents_may as it stands, and changed launch settings the
    /// coordinator shares (a harness's args and env). From an agent, waits for the owner's
    /// answer on their card; exits 75 with the request while they have not answered.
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
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Agents only: ask the owner to run an owner-only method, METHOD with its arguments as
    /// a JSON object. A card in your chat shows both; it runs once, as the owner, when they
    /// allow it, and prints what it answered. Exits 75 with the request while they have
    /// not answered. Approvals and secrets are never run this way.
    Run {
        /// The control method, such as host_start.
        method: String,
        /// The method's arguments, a JSON object.
        #[arg(value_name = "JSON")]
        params: Option<String>,
        /// Seconds to wait for the owner (90 by default, at most 600).
        #[arg(long, value_name = "SECONDS")]
        wait: Option<u64>,
        /// Pick up the answer to a request an earlier run printed; give the same METHOD and JSON.
        #[arg(long, value_name = "ID")]
        request: Option<String>,
    },
}

fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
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
    if let Some(launch) = &state.launch {
        out.push_str("\nThe coordinator's shared launch settings changed:\n");
        for change in &launch.changes {
            out.push_str(&format!("  {}: {}\n", change.title, change.detail));
        }
    }
    out
}

/// What waits for the owner, in a few words; nothing, empty.
fn waits(state: &OwnerAgentsState) -> String {
    let mut waiting = state.pending.clone();
    if state.launch.is_some() {
        waiting.push("the shared launch settings".into());
    }
    waiting.join(", ")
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
    if let Command::Run {
        method,
        params,
        wait,
        request,
    } = command
    {
        let params = match params {
            Some(text) => serde_json::from_str(&text)
                .context("The arguments are a JSON object, such as '{\"id\": 4}'")?,
            None => serde_json::json!({}),
        };
        let again = match &params {
            serde_json::Value::Object(object) if object.is_empty() => {
                format!("vendetta owner run {method}")
            }
            _ => format!("vendetta owner run {method} '{params}'"),
        };
        let Some(result) =
            vendetta_secrets::cli::run_as_agent(&method, params, wait, request, &again)?
        else {
            bail!("`vendetta owner run` is for agents: you are the owner, call {method} yourself");
        };
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    let client = worker()?;
    match command {
        Command::Status { json } => {
            let state = client.request(&OwnerAgents {})?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else {
                print!("{}", text(&state));
                let waits = waits(&state);
                if !waits.is_empty() {
                    println!("Waiting for you: {waits}. Confirm with `vendetta owner confirm`.");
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
            if waits(&state).is_empty() && request.is_none() {
                if !json {
                    print!("{}", text(&state));
                    println!("Nothing waits for your confirmation.");
                }
                return Ok(());
            }
            if !json && request.is_none() {
                print!("{}", text(&state));
            }
            // An agent: the owner confirms on the worker's card. Anyone else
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
            let launch = state.launch.map(|launch| launch.hash);
            let confirmed_launch = launch.is_some();
            let state = client.request(&OwnerAgentsConfirm {
                agents_may: state.configured,
                launch,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else {
                println!("Confirmed. In force: {}.", list(&state.effective));
                if confirmed_launch {
                    println!("Agents started from now on take the shared launch settings.");
                }
            }
        }
        Command::Run { .. } => unreachable!("handled above"),
    }
    Ok(())
}
