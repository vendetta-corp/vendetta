//! `vendetta open LINK`: a `vendetta://conversation/…` link opens its live
//! agent through the worker's `focus_agent`, as a HUD click does, in the
//! terminal the owner is at. The URL handler `install.sh` registers runs it.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use vendetta_agents::terminals::terminal::Terminals;
use vendetta_protocol::reference;

pub(crate) fn command(terminals: &Terminals, client: Option<&str>, link: &str) -> Result<()> {
    let wanted = reference::parse(link).context(
        "Not a Vendetta link; links look like vendetta://conversation/HASH or …/HASH/reply/ANCHOR",
    )?;
    let worker = vendetta_protocol_rt::worker("open")?;
    let own = vendetta_base::enrollment::worker_id();
    let names = |entry: &&Value| reference::names_entry(entry, own.as_deref(), &wanted.hash);
    let listing = worker.call("list_agents", json!({}))?;
    let named = listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(names)
        .filter_map(|agent| Some((agent, agent["conversation_key"].as_str()?, true)));
    let Some(agent) = reference::opened(named, None) else {
        let history = worker.call("list_history", json!({"limit": 2000}))?;
        match history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(names)
        {
            Some(entry) => bail!(
                "That conversation has exited; resume it with `vendetta agent resume {}`",
                entry["conversation_key"].as_str().unwrap_or_default()
            ),
            None => bail!("No agent Vendetta knows has that conversation"),
        }
    };
    let id = agent["id"].as_str().context("The worker named no agent")?;
    // Where the link was clicked, when that is in a terminal; else the worker
    // finds where the owner is.
    let viewport = terminals.current_viewport(client)?;
    worker.request(&vendetta_protocol::rpc::desktop::FocusAgent {
        id: Some(id.to_owned()),
        viewport,
        ..Default::default()
    })?;
    Ok(())
}
