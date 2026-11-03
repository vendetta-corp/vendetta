//! `muxscope open LINK`: a `muxscope://conversation/…` link opens its live
//! agent's pane, through the exact-pane path a HUD click takes, in the
//! terminal the owner is at. The URL handler `install.sh` registers runs it.
use crate::host::Hosts;
use anyhow::{Context, Result, bail, ensure};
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
    let pane = agent["pane"].as_str().unwrap_or_default();
    ensure!(
        !pane.is_empty(),
        "That agent runs in a terminal outside every host Muxscope shows"
    );
    let (viewport, raise) = match hosts.current_viewport(client)? {
        Some(viewport) => (Some(viewport), false),
        None => owner_viewport(hosts),
    };
    crate::navigation::focus_agent(hosts, viewport.as_deref(), pane)?;
    if raise && let Some(viewport) = &viewport {
        raise_window(hosts, viewport);
    }
    Ok(())
}

/// The viewport in the focused desktop window, where a link was clicked;
/// else the one used last, whose window then needs raising.
fn owner_viewport(hosts: &Hosts) -> (Option<String>, bool) {
    let focused = crate::shortcut::focused_window()
        .ok()
        .filter(|window| *window > 0)
        .and_then(|window| hosts.viewport_in(window));
    match focused {
        Some(viewport) => (Some(viewport), false),
        None => (
            hosts
                .viewports()
                .into_iter()
                .next()
                .map(|viewport| viewport.id),
            true,
        ),
    }
}

/// Brings forward the desktop window that holds `viewport`'s terminal, on
/// Hyprland; elsewhere the host showed it as it could.
fn raise_window(hosts: &Hosts, viewport: &str) {
    use muxscope_ui_common::hyprland;
    let Some(terminal) = hosts
        .viewports()
        .into_iter()
        .find(|candidate| candidate.id == viewport)
        .map(|viewport| viewport.pid)
    else {
        return;
    };
    let Ok(mut windows) = hyprland::query::<Vec<hyprland::Window>>("clients") else {
        return;
    };
    windows.retain(|window| window.pid > 0);
    windows.sort_by_key(|window| (window.focus_history < 0, window.focus_history));
    let window = windows.iter().find(|window| {
        u32::try_from(window.pid)
            .is_ok_and(|pid| muxscope_ui_common::desktop::descendant(terminal, pid))
    });
    if let Some(window) = window.filter(|window| hyprland::valid_address(&window.address)) {
        let _ = hyprland::dispatch(&format!(
            "hl.dsp.focus({{ window = \"address:{}\" }})",
            window.address
        ));
    }
}
