//! The desktop for the owner's clients: opening an agent where the owner is,
//! bringing a window forward, and what the terminals in a window show. The
//! terminals show panes; the plugin serving `focus_window` moves desktop focus.

use super::*;
use crate::chooser::choosers::Record;
use vendetta_agents::terminals::terminal::{Terminals, Viewport};
use vendetta_protocol::rpc::desktop::{
    AgentLocation, FocusAgent, FocusWindow, Location, OpenProject, PreviousAgent, ShownViewport,
    WindowViewports,
};
use vendetta_ui_common::desktop::descendant;

pub(super) const METHODS: &[Method] = &[
    ("focus_agent", focus_agent),
    ("focus_window", focus_window),
    ("window_viewports", window_viewports),
    ("master_location", master_location),
    ("agent_location", agent_location),
    ("previous_agent", previous_agent),
    ("open_project", open_project),
];

/// The owner moves desktop focus, from a key or a link too, where no
/// terminal shows; an agent never does.
fn owner_only(control: &mut Control, name: &str) -> Result<()> {
    control.require_not_agent(name)
}

/// Where the Master agent's pane is; see [`vendetta_protocol::rpc::desktop::MasterLocation`].
fn master_location(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let vendetta_protocol::rpc::desktop::MasterLocation {} = serde_json::from_value(arguments)?;
    if let Some(why) = vendetta_agents::agents::master_start::elsewhere() {
        anyhow::bail!(why);
    }
    let project = control
        .master_project()
        .context("No Master is configured on this tmux server")?
        .to_owned();
    let (_, panes) = control.snapshot()?;
    let location = crate::chooser::navigation::master_target(&panes, &project)?;
    Ok(serde_json::to_value(Location {
        location: Some(location),
    })?)
}

/// Where the live agent in a pane is; see [`AgentLocation`].
fn agent_location(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: AgentLocation = serde_json::from_value(arguments)?;
    let (_, panes) = control.snapshot()?;
    let location = crate::chooser::navigation::agent_target(&panes, &args.pane)?;
    Ok(serde_json::to_value(Location {
        location: Some(location),
    })?)
}

/// The previously focused other live agent; see [`PreviousAgent`].
fn previous_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: PreviousAgent = serde_json::from_value(arguments)?;
    let terminals = control.terminals().clone();
    let shown = args
        .viewport
        .as_deref()
        .and_then(|viewport| terminals.innermost(viewport));
    let current = shown
        .as_ref()
        .map(|viewport| viewport.pane.clone())
        .unwrap_or_default();
    // The history of the host the owner looks through comes first; terminals keep
    // their own, and only each one's order is known.
    let kind = shown
        .as_ref()
        .and_then(|viewport| vendetta_terminal::server_kind(&viewport.id));
    let recent = terminals.recent_panes(kind).join(" ");
    let (_, panes) = control.snapshot()?;
    let location = crate::chooser::navigation::previous_agent(&panes, &recent, &current);
    Ok(serde_json::to_value(Location { location })?)
}

/// A project header's session; see [`OpenProject`]. The owner's alone, since
/// it may start a shell.
fn open_project(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: OpenProject = serde_json::from_value(arguments)?;
    let location = crate::chooser::navigation::open_project(control.terminals(), &args.entry)?;
    Ok(serde_json::to_value(Location {
        location: Some(location),
    })?)
}

/// Opens a live agent where the owner is; see [`FocusAgent`].
fn focus_agent(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    owner_only(control, name)?;
    let args: FocusAgent = serde_json::from_value(arguments)?;
    let id = match (args.id, args.process_key) {
        (Some(id), None) => id,
        (None, Some(key)) => {
            let listed = control.call_host("list_agents", json!({}))?;
            listed["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["process_key"] == key.as_str())
                .and_then(|agent| agent["id"].as_str())
                .map(str::to_owned)
                .context("Agent closed or restarted; refresh list_agents")?
        }
        _ => bail!("Name the agent by id or by process_key"),
    };
    let (pane, agent) = control.resolve(&id)?;
    let Some(pane) = pane else {
        // Outside every host: its own terminal's window.
        vendetta_agents::terminals::desktop::focus_window(agent.pid)?;
        return Ok(json!({"viewport": null, "raised": true}));
    };
    let terminals = control.terminals();
    let (viewport, raise) = match args.viewport {
        Some(viewport) => (viewport, false),
        None => owner_viewport(terminals)?,
    };
    terminals.show(Some(&viewport), &pane.location())?;
    let raised = raise && raise_viewport(terminals, &viewport).is_ok();
    Ok(json!({"viewport": viewport, "raised": raised}))
}

/// The viewport in the focused desktop window; else the one used last,
/// whose window then needs bringing forward.
fn owner_viewport(terminals: &Terminals) -> Result<(String, bool)> {
    let focused = vendetta_agents::terminals::desktop::focused_window()
        .ok()
        .filter(|window| *window > 0)
        .and_then(|window| terminals.viewport_in(window));
    if let Some(viewport) = focused {
        return Ok((viewport, false));
    }
    terminals
        .viewports()
        .into_iter()
        .next()
        .map(|viewport| (viewport.id, true))
        .context("No terminal shows Vendetta's terminals; open one")
}

/// Brings forward the desktop window holding `viewport`'s terminal.
fn raise_viewport(terminals: &Terminals, viewport: &str) -> Result<()> {
    let terminal = terminals
        .viewports()
        .into_iter()
        .find(|candidate| candidate.id == viewport)
        .map(|viewport| viewport.pid)
        .context("The terminal disappeared")?;
    vendetta_agents::terminals::desktop::focus_window(terminal)
}

fn focus_window(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    owner_only(control, name)?;
    let args: FocusWindow = serde_json::from_value(arguments)?;
    vendetta_agents::terminals::desktop::focus_window(args.pid)?;
    Ok(json!({}))
}

/// The viewports in a desktop window, outermost first, and whether a full
/// chooser shows in each; see [`WindowViewports`].
fn window_viewports(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let args: WindowViewports = serde_json::from_value(arguments)?;
    let terminals = control.terminals();
    let mut inside: Vec<Viewport> = terminals
        .viewports()
        .into_iter()
        .filter(|viewport| descendant(viewport.pid, args.pid))
        .collect();
    inside.sort_by_key(|viewport| depth(viewport.pid, args.pid));
    let records = if inside.is_empty() {
        Vec::new()
    } else {
        crate::chooser::choosers::live()
    };
    let panes = if records.is_empty() {
        Vec::new()
    } else {
        terminals.panes()?
    };
    let shown: Vec<ShownViewport> = inside
        .iter()
        .map(|viewport| ShownViewport {
            id: viewport.id.clone(),
            width: viewport.width,
            height: viewport.height,
            chooser: chooser_shown(viewport, &records, &panes),
        })
        .collect();
    Ok(json!({ "viewports": shown }))
}

/// Steps from a viewport's process up to the window's.
fn depth(mut pid: u32, window: u32) -> usize {
    let mut steps = 0;
    while pid != window && pid > 1 && steps < 64 {
        pid = vendetta_protocol::process::info(pid).map_or(0, |(parent, _)| parent);
        steps += 1;
    }
    steps
}

/// Whether a full chooser shows in `viewport`: in a pane of the tab it shows,
/// unless that tab shows only another pane, or floating over it.
fn chooser_shown<A>(
    viewport: &Viewport,
    records: &[Record],
    panes: &[vendetta_terminal::Pane<A>],
) -> bool {
    let kind = vendetta_terminal::server_kind(&viewport.id);
    records.iter().any(|record| {
        let mut in_pane = false;
        for pane in panes
            .iter()
            .filter(|pane| !pane.dead && descendant(record.pid, pane.pid))
        {
            in_pane = true;
            if vendetta_terminal::server_kind(&pane.server) == kind
                && pane.window == viewport.window
                && (!viewport.zoomed || pane.id == viewport.pane)
            {
                return true;
            }
        }
        // A floating chooser is no pane's: it shows over the viewport it
        // started from alone, so one on a phone leaves the desktop alone.
        !in_pane && record.client.as_deref() == Some(viewport.id.as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chooser_shows_in_its_tab_or_over_its_viewport() {
        let me = std::process::id();
        let record = |client: Option<&str>| Record {
            pid: me,
            start: String::new(),
            tty: "/dev/null".into(),
            client: client.map(str::to_owned),
        };
        let viewport = |window: &str, pane: &str, zoomed: bool| Viewport {
            id: "/dev/pts/1".into(),
            window: window.into(),
            pane: pane.into(),
            zoomed,
            ..Viewport::default()
        };
        let pane: vendetta_terminal::Pane = serde_json::from_value(json!({
            "server": "/tmp/tmux-1/default", "session": "$1", "session_name": "alpha",
            "managed_project": null, "attached": true, "activity": 0, "window": "@1",
            "window_index": 0, "window_name": "", "window_active": true, "id": "%1",
            "index": 0, "active": true, "pid": me, "command": "", "title": "", "cwd": "",
            "dead": false,
        }))
        .unwrap();
        let panes = [pane];
        let shows = [record(None)];
        assert!(chooser_shown(&viewport("@1", "%2", false), &shows, &panes));
        assert!(!chooser_shown(&viewport("@1", "%2", true), &shows, &panes));
        assert!(chooser_shown(&viewport("@1", "%1", true), &shows, &panes));
        assert!(!chooser_shown(&viewport("@2", "%3", false), &shows, &panes));
        // Floating, over the viewport it names alone.
        let floating = [record(Some("/dev/pts/1"))];
        let none: [vendetta_terminal::Pane; 0] = [];
        assert!(chooser_shown(
            &viewport("@2", "%3", false),
            &floating,
            &none
        ));
        let elsewhere = [record(Some("/dev/pts/9"))];
        assert!(!chooser_shown(
            &viewport("@2", "%3", false),
            &elsewhere,
            &none
        ));
    }
}
