//! Who the owner is: a caller no agent of this worker's runs (rule 1), on a
//! terminal a person is looking at (rule 2). Supervised plugins and a
//! machine's link are the owner's by how they were started, checked apart.
//! Same-user processes are never a security boundary; this keeps agents from
//! owner rights by accident or quietly, and anything that passes shows on
//! the owner's screen.
use crate::terminals::terminal::{Terminals, Viewport};
use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Why a caller is not the owner, and what to do instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The calling process has ended.
    Gone,
    /// An agent of this worker's runs the caller.
    Agent { pid: u32, provider: String },
    /// The caller has no controlling terminal.
    NoTerminal,
    /// Its terminal is a host's pane no owner's viewport shows.
    HiddenPane,
    /// Its terminal floats over a host no owner's viewport shows.
    NoViewer,
    /// An agent's process draws its terminal.
    AgentTerminal { pid: u32 },
    /// Nothing that draws its terminal was found.
    UnknownTerminal,
    /// Over ssh from this machine, from an `ssh` process not found.
    LocalSsh,
    /// An in-process control: the worker acting for itself.
    Worker,
}

/// Who the owner is on one control.
#[derive(Clone)]
pub(crate) enum Owner {
    /// Always: a link whose other end checked already, or a machine's link.
    Always,
    /// As this connection's caller passes the rules.
    Gate(std::sync::Arc<Gate>),
}

const ELSEWHERE: &str = "the chooser or the Vendetta app";

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone => write!(f, "the calling process has ended"),
            Self::Agent { pid, provider } => write!(
                f,
                "an agent ({provider}, pid {pid}) runs this process; ask the owner to do it from {ELSEWHERE}"
            ),
            Self::NoTerminal => write!(
                f,
                "this process has no terminal, as one started in the background (tmux run-shell -b, setsid, nohup after logout, cron, a timer) has none; run it from a terminal you can see, or use {ELSEWHERE}"
            ),
            Self::HiddenPane => write!(
                f,
                "its terminal is a pane no client of yours shows, such as a detached tmux window or session or a background Kitty tab; show that window and try again, or use {ELSEWHERE}"
            ),
            Self::NoViewer => write!(
                f,
                "its terminal is a popup of a terminal no client of yours is attached to; attach to it and try again, or use {ELSEWHERE}"
            ),
            Self::AgentTerminal { pid } => write!(
                f,
                "an agent's process (pid {pid}) draws its terminal; run it from a terminal of your own, or use {ELSEWHERE}"
            ),
            Self::UnknownTerminal => write!(
                f,
                "no terminal or multiplexer could be found drawing its terminal; run it from a terminal you can see, or use {ELSEWHERE}"
            ),
            Self::LocalSsh => write!(
                f,
                "it runs over ssh from this machine, and the ssh process that connected cannot be found; run it from a terminal you can see, or use {ELSEWHERE}"
            ),
            Self::Worker => write!(f, "Vendetta acts here for itself, not for the owner"),
        }
    }
}

type Processes = HashMap<u32, (u32, String)>;

/// Rule 1: the agent of this worker's among `pid` and its ancestors. A
/// provider whose environment names another state directory is another
/// worker's, as an owned test's are; the walk goes on past it.
pub(crate) fn agent_among(pid: u32, processes: &Processes) -> Option<(u32, String)> {
    let state = vendetta_protocol::state_directory();
    agent_among_with(pid, processes, |pid, name| {
        let command_line = vendetta_protocol::process::command_line(pid).unwrap_or_default();
        let harness = crate::agents::harness::detect::harness(name, &command_line)?;
        let environment = vendetta_protocol::process::environment(pid).unwrap_or_default();
        (!elsewhere(&environment, &state)).then(|| harness.id().to_string())
    })
}

fn elsewhere(environment: &[u8], state: &Path) -> bool {
    vendetta_protocol::state_directory_of(environment).is_some_and(|theirs| theirs != state)
}

fn agent_among_with(
    pid: u32,
    processes: &Processes,
    agent: impl Fn(u32, &str) -> Option<String>,
) -> Option<(u32, String)> {
    let mut current = pid;
    for _ in 0..128 {
        let (parent, name) = processes.get(&current)?;
        if let Some(provider) = agent(current, name) {
            return Some((current, provider));
        }
        if *parent <= 1 || *parent == current {
            return None;
        }
        current = *parent;
    }
    None
}

/// A host's pane as rule 2 needs it: its terminal and the process that
/// started it, the host's server.
#[derive(Clone, Debug)]
pub(crate) struct PaneTerminal {
    pub(crate) id: String,
    pub(crate) window: String,
    pub(crate) tty: Option<u64>,
    pub(crate) server: u32,
}

/// Rule 2: whether terminal `tty` shows to a person. A host's pane must be
/// in a tab a viewport whose process `owner_client` accepts shows (only that
/// pane, when it zooms); a terminal a host's server draws but no pane is,
/// a popup, needs such a viewport of that server; any other terminal needs
/// every process holding it (`holders`, asked only then) to be no agent's.
pub(crate) fn shown(
    tty: u64,
    panes: &[PaneTerminal],
    viewports: &[Viewport],
    holders: impl FnOnce() -> Vec<u32>,
    owner_client: impl Fn(u32) -> bool,
) -> Result<(), Refusal> {
    let viewers = || {
        viewports
            .iter()
            .filter(|viewport| !viewport.hidden && owner_client(viewport.pid))
    };
    if let Some(pane) = panes.iter().find(|pane| pane.tty == Some(tty)) {
        return viewers()
            .any(|viewport| {
                viewport.window == pane.window && (!viewport.zoomed || viewport.pane == pane.id)
            })
            .then_some(())
            .ok_or(Refusal::HiddenPane);
    }
    let holders = holders();
    if holders.is_empty() {
        return Err(Refusal::UnknownTerminal);
    }
    if let Some(server) = holders
        .iter()
        .find(|holder| panes.iter().any(|pane| pane.server == **holder))
    {
        return viewers()
            .any(|viewport| {
                panes
                    .iter()
                    .any(|pane| pane.id == viewport.pane && pane.server == *server)
            })
            .then_some(())
            .ok_or(Refusal::NoViewer);
    }
    match holders.iter().find(|holder| !owner_client(**holder)) {
        Some(pid) => Err(Refusal::AgentTerminal { pid: *pid }),
        None => Ok(()),
    }
}

/// One connection's caller, as the owner: checked at its first owner call,
/// and again at each later one until granted; kept once granted.
pub(crate) struct Gate {
    pid: u32,
    start: String,
    granted: AtomicBool,
}

impl Gate {
    pub(crate) fn new(pid: u32) -> Self {
        Self {
            pid,
            start: vendetta_protocol::process::process_start(pid),
            granted: AtomicBool::new(false),
        }
    }

    fn alive(&self) -> bool {
        !self.start.is_empty() && vendetta_protocol::process::process_start(self.pid) == self.start
    }

    /// Rule 1 alone: no agent of this worker's runs the caller.
    pub(crate) fn not_agent(&self) -> Result<(), Refusal> {
        if !self.alive() {
            return Err(Refusal::Gone);
        }
        let processes = crate::agents::discovery::processes();
        match agent_among(self.pid, &processes) {
            Some((pid, provider)) => Err(Refusal::Agent { pid, provider }),
            None => Ok(()),
        }
    }

    /// Whether the caller is the schedule worker of this state directory, as
    /// its record says.
    pub(crate) fn scheduler(&self) -> bool {
        self.alive() && vendetta_scheduler::is_worker(self.pid)
    }

    /// Rules 1 and 2.
    pub(crate) fn owner(&self, terminals: &Terminals) -> Result<(), Refusal> {
        if self.granted.load(Ordering::Acquire) {
            return Ok(());
        }
        if !self.alive() {
            return Err(Refusal::Gone);
        }
        owner_of(self.pid, terminals, 0)?;
        self.granted.store(true, Ordering::Release);
        Ok(())
    }
}

/// How many local ssh hops back rule 2 follows to a terminal it can judge.
const SSH_HOPS: usize = 3;

/// Rules 1 and 2 for `pid`. A terminal an ssh session draws, whose holder
/// root's sshd hides, is the owner's when its connection comes from another
/// machine; from this one, the `ssh` process that made it is judged instead,
/// so an agent's `ssh localhost` is still an agent's.
fn owner_of(pid: u32, terminals: &Terminals, hops: usize) -> Result<(), Refusal> {
    let processes = crate::agents::discovery::processes();
    if let Some((pid, provider)) = agent_among(pid, &processes) {
        return Err(Refusal::Agent { pid, provider });
    }
    let tty = vendetta_protocol::process::controlling_terminal(pid).ok_or(Refusal::NoTerminal)?;
    let panes: Vec<PaneTerminal> = terminals
        .panes::<()>()
        .unwrap_or_default()
        .into_iter()
        .map(|pane| PaneTerminal {
            tty: vendetta_protocol::process::controlling_terminal(pane.pid),
            server: processes.get(&pane.pid).map_or(0, |(parent, _)| *parent),
            id: pane.id,
            window: pane.window,
        })
        .collect();
    match shown(
        tty,
        &panes,
        &terminals.viewports(),
        || vendetta_protocol::process::terminal_holders(pid),
        |pid| pid > 1 && agent_among(pid, &processes).is_none(),
    ) {
        Err(Refusal::UnknownTerminal) => over_ssh(
            vendetta_protocol::process::ssh_client(pid),
            hops,
            |client| owner_of(client, terminals, hops + 1),
        ),
        other => other,
    }
}

/// Rule 2 for a terminal whose holder is hidden, by the ssh session that
/// made it, if any; `local` judges the `ssh` process of a connection from
/// this machine.
fn over_ssh(
    client: Option<vendetta_protocol::process::SshClient>,
    hops: usize,
    local: impl FnOnce(u32) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    use vendetta_protocol::process::SshClient;
    match client {
        None => Err(Refusal::UnknownTerminal),
        Some(SshClient::Remote) => Ok(()),
        Some(SshClient::Local(Some(pid))) if hops < SSH_HOPS => local(pid),
        Some(SshClient::Local(_)) => Err(Refusal::LocalSsh),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: &str, window: &str, tty: u64, server: u32) -> PaneTerminal {
        PaneTerminal {
            id: id.into(),
            window: window.into(),
            tty: Some(tty),
            server,
        }
    }

    fn viewport(pid: u32, window: &str, pane: &str, zoomed: bool) -> Viewport {
        Viewport {
            id: format!("/dev/pts/{pid}"),
            pid,
            pane: pane.into(),
            window: window.into(),
            zoomed,
            ..Viewport::default()
        }
    }

    // A tmux server (pid 10) with a shown window @1 (%1, %2) and a detached
    // window @2 (%3), a Kitty (pid 20) with an active tab and a background one.
    fn panes() -> Vec<PaneTerminal> {
        vec![
            pane("%1", "@1", 101, 10),
            pane("%2", "@1", 102, 10),
            pane("%3", "@2", 103, 10),
            pane("k:20_1", "t:20_1", 201, 20),
            pane("k:20_2", "t:20_2", 202, 20),
        ]
    }

    const AGENT: u32 = 666;
    const OWNER_CLIENT: u32 = 30;

    fn owner_client(pid: u32) -> bool {
        pid != AGENT
    }

    fn check(tty: u64, viewports: &[Viewport], holders: Vec<u32>) -> Result<(), Refusal> {
        shown(tty, &panes(), viewports, || holders, owner_client)
    }

    #[test]
    fn a_pane_in_a_shown_window_is_the_owners() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(101, &viewports, vec![]), Ok(()));
        assert_eq!(check(102, &viewports, vec![]), Ok(()));
    }

    #[test]
    fn a_detached_window_is_not() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(103, &viewports, vec![10]), Err(Refusal::HiddenPane));
        assert_eq!(check(103, &[], vec![10]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_zoomed_window_shows_only_its_pane() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", true)];
        assert_eq!(check(101, &viewports, vec![]), Ok(()));
        assert_eq!(check(102, &viewports, vec![]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_window_only_an_agents_client_shows_is_not() {
        let viewports = [viewport(AGENT, "@1", "%1", false)];
        assert_eq!(check(101, &viewports, vec![]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_background_kitty_tab_is_not() {
        let mut background = viewport(2002, "t:20_2", "k:20_2", false);
        background.hidden = true;
        let viewports = [viewport(2001, "t:20_1", "k:20_1", false), background];
        assert_eq!(check(201, &viewports, vec![20]), Ok(()));
        assert_eq!(check(202, &viewports, vec![20]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_popup_needs_an_owners_client_of_its_server() {
        let owner = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(150, &owner, vec![10]), Ok(()));
        assert_eq!(check(150, &[], vec![10]), Err(Refusal::NoViewer));
        let agents = [viewport(AGENT, "@1", "%1", false)];
        assert_eq!(check(150, &agents, vec![10]), Err(Refusal::NoViewer));
        // A client of another server does not show this one's popups.
        let kitty = [viewport(2001, "t:20_1", "k:20_1", false)];
        assert_eq!(check(150, &kitty, vec![10]), Err(Refusal::NoViewer));
    }

    #[test]
    fn a_terminal_outside_every_host_is_its_holders() {
        assert_eq!(check(300, &[], vec![400]), Ok(()));
        assert_eq!(
            check(300, &[], vec![400, AGENT]),
            Err(Refusal::AgentTerminal { pid: AGENT })
        );
        assert_eq!(check(300, &[], vec![]), Err(Refusal::UnknownTerminal));
    }

    #[test]
    fn an_ssh_terminal_is_judged_by_where_its_connection_comes_from() {
        use vendetta_protocol::process::SshClient;
        let never = |_| -> Result<(), Refusal> { panic!("no local client") };
        assert_eq!(over_ssh(None, 0, never), Err(Refusal::UnknownTerminal));
        assert_eq!(over_ssh(Some(SshClient::Remote), 0, never), Ok(()));
        assert_eq!(
            over_ssh(Some(SshClient::Local(None)), 0, never),
            Err(Refusal::LocalSsh)
        );
        // From this machine, the ssh process's own standing decides.
        let agent = |pid| {
            Err(Refusal::Agent {
                pid,
                provider: "claude".into(),
            })
        };
        assert_eq!(
            over_ssh(Some(SshClient::Local(Some(AGENT))), 0, agent),
            Err(Refusal::Agent {
                pid: AGENT,
                provider: "claude".into()
            })
        );
        assert_eq!(
            over_ssh(Some(SshClient::Local(Some(OWNER_CLIENT))), 0, |_| Ok(())),
            Ok(())
        );
        assert_eq!(
            over_ssh(
                Some(SshClient::Local(Some(OWNER_CLIENT))),
                SSH_HOPS,
                |_| Ok(())
            ),
            Err(Refusal::LocalSsh)
        );
    }

    #[test]
    fn rule_one_walks_past_another_workers_agents() {
        // 5: the real agent; 6: an owned test's agent under it; 7: the caller.
        let processes: Processes = [
            (5, (1, "claude".to_owned())),
            (6, (5, "claude".to_owned())),
            (7, (6, "python3".to_owned())),
            (8, (1, "zsh".to_owned())),
        ]
        .into_iter()
        .collect();
        let agent = |pid: u32, name: &str| (name == "claude" && pid != 6).then(|| name.to_owned());
        assert_eq!(
            agent_among_with(7, &processes, agent),
            Some((5, "claude".to_owned()))
        );
        assert_eq!(agent_among_with(8, &processes, agent), None);
    }

    #[test]
    fn another_state_directory_is_another_workers() {
        let state = Path::new("/home/me/.local/state/vendetta");
        assert!(elsewhere(b"XDG_STATE_HOME=/tmp/test/state\0", state));
        assert!(!elsewhere(b"XDG_STATE_HOME=/home/me/.local/state\0", state));
        assert!(!elsewhere(b"PATH=/usr/bin\0", state));
    }
}
