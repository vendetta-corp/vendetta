//! `muxscope open LINK`: a `muxscope://conversation/…` link opens its live
//! agent through the worker's `focus_agent`, as a HUD click does, in the
//! terminal the owner is at. The URL handler `install.sh` registers runs it.
use crate::host::Hosts;
use anyhow::{Context, Result, bail};
use muxscope_protocol::reference;
use serde_json::{Value, json};

pub(crate) fn command(hosts: &Hosts, client: Option<&str>, link: &str) -> Result<()> {
    let wanted = reference::parse(link).context(
        "Not a Muxscope link; links look like muxscope://conversation/HASH or …/HASH/reply/ANCHOR",
    )?;
    let worker = muxscope_protocol::Client::connect(&muxscope_protocol::socket_path()?, "open")
        .context("The Muxscope worker is not running; start it with `muxscope notify start`")?;
    let names = |entry: &&Value| {
        entry["conversation_key"]
            .as_str()
            .is_some_and(|key| reference::conversation_hash(key) == wanted.hash)
    };
    let listing = worker.call("list_agents", json!({}))?;
    let Some(agent) = listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(names)
    else {
        let history = worker.call("list_history", json!({"limit": 2000}))?;
        match history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(names)
        {
            Some(entry) => bail!(
                "That conversation has exited; resume it with `muxscope agent resume {}`",
                entry["conversation_key"].as_str().unwrap_or_default()
            ),
            None => bail!("No agent Muxscope knows has that conversation"),
        }
    };
    let id = agent["id"].as_str().context("The worker named no agent")?;
    // Where the link was clicked, when that is in a terminal; else the worker
    // finds where the owner is.
    let viewport = hosts.current_viewport(client)?;
    worker.request(&muxscope_protocol::rpc::desktop::FocusAgent {
        id: Some(id.to_owned()),
        viewport,
        ..Default::default()
    })?;
    Ok(())
}
