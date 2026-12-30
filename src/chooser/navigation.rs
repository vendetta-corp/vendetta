//! Navigation that needs agents, for the CLI and the keys the terminals bind:
//! the worker names the Master's pane, an agent's, the previously focused
//! agent's, or a project header's session, and the command shows it here.
use anyhow::{Context, Result, ensure};
use vendetta_agents::terminals::terminal::{Pane, TerminalRef, Terminals};
use vendetta_protocol::rpc::desktop::{
    AgentLocation, ChooserFocusMaster, MasterLocation, PreviousAgent,
};
use vendetta_terminal::keys::{ChooserView, chooser_args};

/// The worker, which finds agents; navigation only shows what it names.
fn worker(name: &str) -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::worker(name)
}

/// Open the exact pane running the Master agent, never merely the project's
/// selected terminal.
/// The Master's pane, shown in `viewport`; a chooser showing there selects
/// the Master itself instead.
pub(crate) fn focus_master(terminals: &Terminals, viewport: Option<&str>) -> Result<()> {
    let worker = worker("master-focus")?;
    if let Some(viewport) = viewport
        && worker
            .request(&ChooserFocusMaster {
                viewport: viewport.to_owned(),
            })?
            .forwarded
    {
        return Ok(());
    }
    let found = worker.request(&MasterLocation {})?;
    let target = found.location.context("The Master agent is not running")?;
    terminals.show(viewport, &target)
}

/// Open the live agent in exactly `pane`; a pane without one is refused.
pub(crate) fn focus_agent(terminals: &Terminals, viewport: Option<&str>, pane: &str) -> Result<()> {
    let found = worker("agent-focus")?.request(&AgentLocation {
        pane: pane.to_owned(),
    })?;
    let target = found
        .location
        .with_context(|| format!("No live agent runs in pane {pane}"))?;
    terminals.show(viewport, &target)
}

/// The Master's pane among `panes`: its agent's, in the Master's folder in
/// `project`; a linked pane prefers its membership in the project session.
pub(crate) fn master_target(panes: &[Pane], project: &str) -> Result<TerminalRef> {
    let candidates: Vec<_> = panes
        .iter()
        .filter(|pane| {
            !pane.dead
                && !pane.agents.is_empty()
                && vendetta_agents::agents::launch::master_pane(project, pane)
        })
        .collect();
    let first = candidates
        .iter()
        .find(|pane| pane.session_name == project)
        .or_else(|| candidates.first())
        .with_context(|| format!("The Master agent is not running in project {project:?}"))?;
    ensure!(
        candidates
            .iter()
            .all(|pane| pane.server == first.server && pane.id == first.id),
        "Master project {project:?} has multiple agent terminals"
    );
    Ok(first.location())
}

/// The live agent's pane `pane` among `panes`.
pub(crate) fn agent_target(panes: &[Pane], pane: &str) -> Result<TerminalRef> {
    ensure!(
        pane.starts_with('%') && pane.len() > 1,
        "Name a pane by its ID, such as %12"
    );
    panes
        .iter()
        .find(|candidate| !candidate.dead && candidate.id == pane && !candidate.agents.is_empty())
        .map(Pane::location)
        .with_context(|| format!("No live agent runs in pane {pane}"))
}

/// Open a sandbox's agent: the worker opens or finds the host pane attached
/// to the sandbox and selects the agent inside; this shows that pane.
pub(crate) fn focus_sandbox_agent(
    terminals: &Terminals,
    viewport: Option<&str>,
    key: &str,
) -> Result<()> {
    let client =
        vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "agent-focus")
            .context("Opening a sandbox's agent needs the worker")?;
    let focused = client.call(
        "focus_sandbox_agent",
        serde_json::json!({"process_key": key}),
    )?;
    let pane = focused["host_pane"]
        .as_str()
        .context("The worker named no attach pane")?;
    let target = terminals
        .panes::<()>()?
        .into_iter()
        .find(|candidate| !candidate.dead && candidate.id == pane)
        .with_context(|| format!("The attach pane {pane} is gone"))?;
    terminals.show(viewport, &target.location())
}

/// Open the most recently focused live agent other than the viewport's pane.
pub(crate) fn focus_previous_agent(terminals: &Terminals, viewport: Option<&str>) -> Result<()> {
    let viewport = terminals.current_viewport(viewport)?;
    let found = worker("last-agent")?.request(&PreviousAgent {
        viewport: viewport.clone(),
    })?;
    match found.location {
        Some(target) => terminals.show(viewport.as_deref(), &target),
        None => {
            // tmux shows what a key binding prints over the pane.
            if vendetta_protocol_rt::person_reads(&std::io::stdout()) {
                println!("No other agent is running");
            }
            Ok(())
        }
    }
}

/// The most recently focused other live agent, else the first other agent in
/// HUD order; `None` when no other agent is running.
pub(crate) fn previous_agent(panes: &[Pane], recent: &str, current: &str) -> Option<TerminalRef> {
    recent
        .split_whitespace()
        .filter(|id| *id != current)
        .find_map(|id| {
            panes
                .iter()
                .find(|pane| pane.id == id && !pane.dead && !pane.agents.is_empty())
        })
        .or_else(|| {
            vendetta_agents::agents::discovery::ranked_agents(panes, usize::MAX)
                .into_iter()
                .map(|item| item.pane)
                .find(|pane| pane.id != current)
        })
        .map(Pane::location)
}

/// Toggle the Agents of the project a viewport shows between the pane in view
/// alone and every pane of their tab laid out. In the Agents tab, zoomed, the
/// tab lays out with focus staying put; laid out, the pane in focus zooms, the
/// one last shown or the one the owner moved to. From another tab of the
/// project, its Agents tab shows laid out.
pub(crate) fn toggle_agents_layout(terminals: &Terminals, viewport: Option<&str>) -> Result<()> {
    let viewport = terminals
        .current_viewport(viewport)?
        .context("This project's Agents need a terminal that shows them")?;
    let shown = terminals
        .innermost(&viewport)
        .context("Originating terminal disappeared")?;
    let backend = terminals.terminal_of(&shown.id)?;
    let (target, zoomed) = agents_layout(&backend.panes()?, &shown)?;
    backend.zoom(Some(&shown.id), &target, zoomed)
}

/// The pane [`toggle_agents_layout`] shows, and whether zoomed.
fn agents_layout<A>(
    panes: &[vendetta_terminal::Pane<A>],
    shown: &vendetta_terminal::Viewport,
) -> Result<(TerminalRef, bool)> {
    let here = panes
        .iter()
        .filter(|pane| pane.id == shown.pane)
        .max_by_key(|pane| pane.session == shown.session)
        .context("This terminal shows no project")?;
    if panes
        .iter()
        .any(|pane| pane.window == shown.window && pane.managed_project.is_some())
    {
        return Ok((here.location(), !shown.zoomed));
    }
    let project = here.project();
    // The Agents tab in this session first, as linked into others.
    let agents = panes
        .iter()
        .filter(|pane| pane.project() == project && pane.managed_project.is_some())
        .max_by_key(|pane| (pane.session == here.session, pane.active, pane.activity))
        .with_context(|| format!("{project} has no Agents yet"))?;
    let focused = panes
        .iter()
        .find(|pane| pane.session == agents.session && pane.window == agents.window && pane.active)
        .unwrap_or(agents);
    Ok((focused.location(), false))
}

/// The session of an archived conversation's project: the existing one, or
/// an ordinary shell session in the recorded directory. A project header never
/// resumes one of its conversations.
pub(crate) fn open_project(
    terminals: &vendetta_terminal::client::Terminals,
    entry: &vendetta_agents::agents::history::Entry,
) -> Result<TerminalRef> {
    let project = &entry.project;
    ensure!(
        !project.is_empty() && !project.chars().any(char::is_control) && !project.contains(':'),
        "The original project name is not a valid session name"
    );
    let (backend, existing) = terminals
        .find_project(project, &entry.server)
        .or_else(|error| {
            // Its host's identity may have ended; the project still has a home.
            if entry.server.is_empty() {
                Err(error)
            } else {
                terminals.find_project(project, "")
            }
        })?;
    let server = backend.server_key()?;
    ensure!(
        entry.server.is_empty()
            || vendetta_agents::agents::history::server_namespace(&server)
                == vendetta_agents::agents::history::server_namespace(&entry.server),
        "This history belongs to a different terminal"
    );
    if let Some(id) = existing {
        return Ok(TerminalRef::new(server, id));
    }
    let mut entry = entry.clone();
    vendetta_agents::agents::harness::recover_metadata(&mut entry)?;
    let cwd = entry.cwd;
    ensure!(
        !cwd.is_empty()
            && std::path::Path::new(&cwd).is_absolute()
            && !cwd.chars().any(char::is_control)
            && std::path::Path::new(&cwd).is_dir(),
        "The saved working directory is missing or unavailable: {cwd}"
    );
    vendetta_base::settings::person::refuse_host("a terminal session")?;
    vendetta_base::settings::sandboxes::refuse_clone(&cwd)?;
    // A project header opens an ordinary session, not one of its archived
    // conversations. Leave provider/session IDs out of the launch path.
    backend.create_session(project, &cwd)
}

/// Show the chooser in a popup over `viewport`.
pub(crate) fn popup(
    terminals: &Terminals,
    viewport: &str,
    config: Option<&std::path::Path>,
    view: ChooserView,
) -> Result<()> {
    let command = chooser_command(terminals, Some(viewport), config, view)?;
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    terminals.popup(viewport, view.title(), &command)
}

/// The chooser's argv (`vendetta tui`), for `viewport` or for none.
pub(crate) fn chooser_command(
    terminals: &Terminals,
    viewport: Option<&str>,
    config: Option<&std::path::Path>,
    view: ChooserView,
) -> Result<Vec<String>> {
    let vendetta = vendetta_plugins::sibling("vendetta")?
        .to_string_lossy()
        .into_owned();
    let mut command = vec![vendetta, "tui".to_owned()];
    command.extend(chooser_args(
        view,
        Some(&terminals.socket().to_string_lossy()),
        viewport,
        config.map(|path| path.to_string_lossy()).as_deref(),
    ));
    Ok(command)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::master_pane;
    use vendetta_agents::agents::discovery::Agent;

    #[test]
    fn master_focus_targets_the_master_agent_not_the_selected_terminal() {
        let agent = Agent {
            provider: "claude".parse().unwrap(),
            title: "Existing Master".into(),
            pid: 100,
            session_id: "master-thread".into(),
            state: vendetta_agents::agents::discovery::State::Running,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: vendetta_protocol_rt::master_directory()
                .to_string_lossy()
                .into_owned(),
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            background: None,
            running_jobs: 0,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
        };
        let mut shell = master_pane();
        shell.active = true;
        shell.window_active = true;
        assert!(master_target(&[shell.clone()], "configured-master").is_err());
        let mut master = shell.clone();
        master.id = "%9".into();
        master.window = "@9".into();
        master.managed_project = Some("configured-master".into());
        master.active = false;
        master.window_active = false;
        master.agents.push(agent);
        let panes = [shell.clone(), master.clone()];
        assert_eq!(
            master_target(&panes, "configured-master").unwrap(),
            master.location()
        );
        assert!(master_target(&panes, "other").is_err());
        // A linked membership of the same pane is the same Master.
        let mut linked = master.clone();
        linked.session = "$2".into();
        linked.session_name = "elsewhere".into();
        assert_eq!(
            master_target(&[linked.clone(), master.clone()], "configured-master").unwrap(),
            master.location()
        );
        let mut second = master.clone();
        second.id = "%10".into();
        assert!(master_target(&[master.clone(), second], "configured-master").is_err());
        master.dead = true;
        assert!(master_target(&[shell, master], "configured-master").is_err());
    }

    #[test]
    fn the_agents_layout_toggles_in_their_tab_and_opens_it_from_another() {
        let pane =
            |window: &str, id: &str, managed: bool, active: bool| vendetta_terminal::Pane::<()> {
                window: window.into(),
                id: id.into(),
                managed_project: managed.then(|| "site".into()),
                active,
                session_name: "site".into(),
                ..master_pane().empty()
            };
        let panes = [
            pane("@1", "%1", true, false),
            pane("@1", "%2", true, true),
            pane("@2", "%3", false, true),
        ];
        let shown = |window: &str, pane: &str, zoomed| vendetta_terminal::Viewport {
            pane: pane.into(),
            session: panes[0].session.clone(),
            window: window.into(),
            zoomed,
            ..Default::default()
        };
        // In the Agents tab: zoomed lays out, laid out zooms, both on the pane in view.
        assert_eq!(
            agents_layout(&panes, &shown("@1", "%2", true)).unwrap(),
            (panes[1].location(), false)
        );
        assert_eq!(
            agents_layout(&panes, &shown("@1", "%1", false)).unwrap(),
            (panes[0].location(), true)
        );
        // From another tab, the Agents laid out with their focused pane.
        assert_eq!(
            agents_layout(&panes, &shown("@2", "%3", true)).unwrap(),
            (panes[1].location(), false)
        );
        // A project without Agents is refused.
        let error = agents_layout(&panes[2..], &shown("@2", "%3", false)).unwrap_err();
        assert_eq!(error.to_string(), "site has no Agents yet");
    }

    #[test]
    fn previous_agent_prefers_recent_focus_then_hud_order() {
        let agent = Agent {
            provider: "codex".parse().unwrap(),
            title: "agent".into(),
            pid: 100,
            session_id: "thread".into(),
            state: vendetta_agents::agents::discovery::State::Idle,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: vendetta_protocol_rt::master_directory()
                .to_string_lossy()
                .into_owned(),
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            background: None,
            running_jobs: 0,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
        };
        let pane = |id: &str, agent: Option<&Agent>| {
            let mut pane = master_pane();
            pane.id = id.into();
            pane.agents.extend(agent.cloned().map(|mut agent| {
                agent.pid = id[1..].parse().unwrap();
                agent
            }));
            pane
        };
        let current = pane("%1", Some(&agent));
        let shell = pane("%2", None);
        let mut gone = pane("%3", Some(&agent));
        gone.dead = true;
        let previous = pane("%4", Some(&agent));
        let older = pane("%5", Some(&agent));
        let panes = [current, shell, gone, previous.clone(), older];
        let recent = "%1 %2 %1 %3 %9 %4 %5 %4";
        assert_eq!(
            previous_agent(&panes, recent, "%1"),
            Some(previous.location())
        );
        // From a shell, the most recent agent is the current one's pane.
        assert_eq!(
            previous_agent(&panes, recent, "%2"),
            Some(panes[0].location())
        );
        // Without a recorded one, the first other agent in HUD order.
        assert!(
            previous_agent(&panes, "%1 %2", "%1")
                .is_some_and(|target| target != panes[0].location())
        );
        assert_eq!(previous_agent(&panes[..1], "", "%1"), None);
    }
}
