//! The chooser's and CLI's tmux navigation that needs agents: the Master,
//! an agent's exact pane, the previously focused agent, and project headers.
use crate::host::{Pane, TerminalRef};
use anyhow::{Context, Result, ensure};
use muxscope_tmux::Tmux;

/// Pane IDs, newest first, recorded by the focus hooks in `integrations/tmux.conf`.
const FOCUS_OPTION: &str = "@muxscope-focus";

/// Open the exact pane running the Master agent, never merely the project's
/// selected terminal.
pub fn focus_master(tmux: &Tmux, client: Option<&str>, project: &str) -> Result<()> {
    let mut panes = tmux.panes()?;
    crate::codex::Monitor::default().refresh(&mut panes);
    let target = master_target(&panes, project)?;
    tmux.open(client, &target)
}

/// Open the live agent in exactly `pane`; a pane without one is refused.
pub fn focus_agent(tmux: &Tmux, client: Option<&str>, pane: &str) -> Result<()> {
    ensure!(
        muxscope_tmux::exact_id(pane, '%'),
        "Name a pane by its ID, such as %12"
    );
    let mut panes = tmux.panes()?;
    crate::codex::Monitor::default().refresh(&mut panes);
    let target = panes
        .iter()
        .find(|candidate| !candidate.dead && candidate.id == pane && !candidate.agents.is_empty())
        .with_context(|| format!("No live agent runs in pane {pane}"))?;
    tmux.open(client, &target.location())
}

/// Open the most recently focused live agent other than the client's pane.
pub fn focus_previous_agent(tmux: &Tmux, client: Option<&str>) -> Result<()> {
    let client = tmux.navigation_client(client)?;
    let mut args = vec!["display-message", "-p"];
    if let Some(client) = client.as_deref() {
        args.extend(["-c", client]);
    }
    args.push("#{pane_id}");
    let current = tmux.call(&args)?;
    let recent = tmux.call(&["show-options", "-gqv", FOCUS_OPTION])?;
    let mut panes = tmux.panes()?;
    crate::codex::Monitor::default().refresh(&mut panes);
    match previous_agent(&panes, &recent, current.trim()) {
        Some(target) => tmux.open(client.as_deref(), &target),
        None => Ok(()),
    }
}

/// The most recently focused other live agent, else the first other agent in
/// HUD order; `None` when no other agent is running.
fn previous_agent(panes: &[Pane], recent: &str, current: &str) -> Option<TerminalRef> {
    recent
        .split_whitespace()
        .filter(|id| *id != current)
        .find_map(|id| {
            panes
                .iter()
                .find(|pane| pane.id == id && !pane.dead && !pane.agents.is_empty())
        })
        .or_else(|| {
            crate::codex::ranked_agents(panes, usize::MAX)
                .into_iter()
                .map(|item| item.pane)
                .find(|pane| pane.id != current)
        })
        .map(Pane::location)
}

/// A linked pane prefers its membership in the project session.
fn master_target(panes: &[Pane], project: &str) -> Result<TerminalRef> {
    let candidates: Vec<_> = panes
        .iter()
        .filter(|pane| !pane.dead && pane.project() == project && !pane.agents.is_empty())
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

/// The session of an archived conversation's project: the existing one, or
/// an ordinary shell session in the recorded directory. A project header never
/// resumes one of its conversations.
pub fn open_project(tmux: &Tmux, entry: &crate::history::Entry) -> Result<String> {
    tmux.open_project(&entry.project, &entry.server, || {
        let mut entry = entry.clone();
        crate::providers::recover_metadata(&mut entry)?;
        Ok(entry.cwd)
    })
}

/// Show the chooser in a popup over `client`.
pub fn popup(
    tmux: &Tmux,
    client: &str,
    config: Option<&std::path::Path>,
    focus: Option<crate::config::Focus>,
    overview: bool,
) -> Result<()> {
    let executable = std::env::current_exe()?;
    let executable = executable.to_string_lossy();
    let socket = tmux.socket.to_string_lossy();
    let config = config.map(|path| path.to_string_lossy());
    let mut command = vec![&*executable, "--socket", &socket, "--client", client];
    if let Some(path) = &config {
        command.extend(["--config", path]);
    }
    if let Some(focus) = focus {
        command.extend(["--focus", focus.argument()]);
    }
    if overview {
        command.push("--overview");
    }
    let title = if overview { " Overview " } else { " Muxscope " };
    tmux.popup(client, title, &command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::Agent;
    use crate::host::tests::master_pane;
    use muxscope_protocol::Provider;

    #[test]
    fn master_focus_targets_the_master_agent_not_the_selected_terminal() {
        let agent = Agent {
            provider: Provider::Claude,
            title: "Existing Master".into(),
            pid: 100,
            session_id: "master-thread".into(),
            state: crate::codex::State::Running,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: String::new(),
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
    fn previous_agent_prefers_recent_focus_then_hud_order() {
        let agent = Agent {
            provider: Provider::Codex,
            title: "agent".into(),
            pid: 100,
            session_id: "thread".into(),
            state: crate::codex::State::Idle,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: String::new(),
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
