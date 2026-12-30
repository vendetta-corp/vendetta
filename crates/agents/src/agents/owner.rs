//! Who the owner is: a caller no agent of this worker's runs (rule 1), on a
//! terminal a person is looking at (rule 2). Supervised plugins and a
//! sandbox's link are the owner's by how they were started, checked apart.
//! Same-user processes are never a security boundary; this keeps agents from
//! owner rights by accident or quietly, and anything that passes shows on
//! the owner's screen.
use crate::terminals::terminal::{Terminals, Viewport};
use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use vendetta_protocol_rt::process::Terminal;

/// Why a caller is not the owner, and what to do instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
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
    /// Only clients whose own terminal does not show, as the first says why,
    /// show its terminal.
    UnseenClient(Box<Refusal>),
    /// An agent's process draws its terminal.
    AgentTerminal { pid: u32 },
    /// Nothing that draws its terminal was found.
    UnknownTerminal,
    /// A terminal whose plugin is configured to run (`kind`: the configured
    /// tmux server, or the program of that name) draws its terminal, and
    /// that plugin does not answer.
    HostNotAnswering { kind: String },
    /// Such a terminal draws its terminal, and its plugin lists no pane it
    /// matches.
    UnlistedPane { kind: String },
    /// A tmux server draws its terminal, and none listens on the configured
    /// tmux socket, as when its file was removed while the server runs on.
    NoTmuxListening,
    /// Over ssh from this host, from an `ssh` process not found.
    LocalSsh,
    /// The worker just started and does not know every harness yet, nor what runs the caller.
    Starting,
    /// An in-process control: the worker acting for itself.
    Worker,
    /// Another worker asks for one who is not its owner.
    Elsewhere,
}

impl Refusal {
    /// What refused the caller, or the client its terminal shows in.
    fn root(&self) -> &Self {
        match self {
            Self::UnseenClient(why) => why.root(),
            why => why,
        }
    }

    /// Whether what refused the caller is an agent.
    pub fn is_agent(&self) -> bool {
        matches!(self.root(), Self::Agent { .. } | Self::AgentTerminal { .. })
    }

    /// Whether the plugin of the terminal's host does not answer.
    pub fn is_silent_host(&self) -> bool {
        matches!(self.root(), Self::HostNotAnswering { .. })
    }

    /// Whether a worker that finds its terminals may answer otherwise.
    pub fn is_unknown_host(&self) -> bool {
        self.is_silent_host() || matches!(self.root(), Self::UnlistedPane { .. })
    }
}

/// Who the owner is on one control.
#[derive(Clone)]
pub enum Owner {
    /// Always: a link whose other end checked already, or a sandbox's link.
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
            Self::UnseenClient(why) => write!(
                f,
                "the terminal client that shows its terminal is not in sight itself: {why}"
            ),
            Self::AgentTerminal { pid } => write!(
                f,
                "an agent's process (pid {pid}) draws its terminal; run it from a terminal of your own, or use {ELSEWHERE}"
            ),
            Self::UnknownTerminal => write!(
                f,
                "no terminal or multiplexer could be found drawing its terminal; run it from a terminal you can see, or use {ELSEWHERE}"
            ),
            Self::HostNotAnswering { kind } => write!(
                f,
                "Vendetta's {kind} plugin is not answering; try again shortly, or use {ELSEWHERE}: whether a client of yours shows its {kind} pane cannot be told until it does"
            ),
            Self::NoTmuxListening => write!(
                f,
                "its terminal is a tmux pane, and no tmux server listens on the socket Vendetta is configured for, as when that socket's file was removed while its server runs on, so whether a client of yours shows the pane cannot be told; restart that tmux server, or use {ELSEWHERE}"
            ),
            Self::UnlistedPane { kind } => write!(
                f,
                "its terminal is a {kind} pane that matches none of the panes Vendetta's {kind} plugin lists, as when it only just opened, or the process that opened it has ended while another still runs in it; try again, run it from a new pane, or use {ELSEWHERE}"
            ),
            Self::LocalSsh => write!(
                f,
                "it runs over ssh from this host, and the ssh process that connected cannot be found; run it from a terminal you can see, or use {ELSEWHERE}"
            ),
            Self::Starting => write!(
                f,
                "the worker does not know its agents yet; call again in a moment"
            ),
            Self::Worker => write!(f, "Vendetta acts here for itself, not for the owner"),
            Self::Elsewhere => write!(
                f,
                "someone other than the owner asks from another computer; ask the owner to do it from {ELSEWHERE}"
            ),
        }
    }
}

type Processes = HashMap<u32, (u32, String)>;

/// Rule 1: the agent of this worker's among `pid` and its ancestors, or the
/// background server that runs agents' conversations, and their tools. A
/// provider whose environment names another state directory is another
/// worker's, as an owned test's are; the walk goes on past it.
pub(crate) fn agent_among(pid: u32, processes: &Processes) -> Option<(u32, String)> {
    let state = vendetta_protocol_rt::state_directory();
    agent_among_with(pid, processes, |pid, name| {
        let command_line = vendetta_protocol_rt::process::command_line(pid).unwrap_or_default();
        let harness = crate::agents::harness::detect::agent(name, &command_line, pid)
            .or_else(|| crate::agents::harness::detect::shared_server(name, &command_line))?;
        let environment = vendetta_protocol_rt::process::environment(pid).unwrap_or_default();
        (!elsewhere(&environment, &state)).then(|| harness.id().to_string())
    })
}

fn elsewhere(environment: &[u8], state: &Path) -> bool {
    vendetta_protocol_rt::state_directory_of(environment).is_some_and(|theirs| theirs != state)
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

/// How long the configured tmux server's socket is given to accept the
/// connection that names its listener.
const LISTENER_BY: std::time::Duration = std::time::Duration::from_secs(1);

/// What the hosts answered during one check.
#[derive(Default)]
struct Asked {
    /// The configured tmux socket's listener; `None` when it cannot be told.
    listener: OnceCell<Option<Option<u32>>>,
    /// [`Terminals::reported_hosts`] by kind.
    reported: RefCell<HashMap<String, Option<Vec<u32>>>>,
}

/// The refusal for a terminal `holders` hold that no listed pane matched,
/// from what the worker sees now: [`unlisted_refusal`].
fn unlisted_terminal(
    terminals: &Terminals,
    holders: &[u32],
    processes: &Processes,
    asked: &Asked,
) -> Option<Refusal> {
    let socket = terminals.socket();
    unlisted_refusal(
        holders,
        |holder| processes.get(&holder).map(|(_, name)| name.as_str()),
        &crate::agents::terminal::plugin_kinds(),
        || {
            asked
                .listener
                .get_or_init(|| listener(socket).ok())
                .ok_or_else(|| std::io::Error::other("its listener cannot be told"))
        },
        |holder| {
            vendetta_protocol_rt::process::listening_paths(holder)
                .map(|paths| paths.iter().any(|path| same_socket(path, socket)))
        },
        |kind| {
            asked
                .reported
                .borrow_mut()
                .entry(kind.to_owned())
                .or_insert_with(|| terminals.reported_hosts(kind))
                .clone()
        },
        |kind| {
            terminals
                .backends()
                .iter()
                .any(|backend| backend.kind() == kind)
        },
    )
}

/// Whether socket paths `a` and `b` name the same place, though the file
/// itself may be gone.
fn same_socket(a: &Path, b: &Path) -> bool {
    let place = |path: &Path| {
        path.parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name))
            .unwrap_or_else(|| path.to_owned())
    };
    place(a) == place(b)
}

/// The refusal for a terminal `holders` hold that no listed pane matched,
/// when one of them is a host whose plugin is configured to run (`kinds`):
/// for tmux, the configured server, which listens on the configured socket
/// (`tmux_listener`), or, while none does, still listens on its removed path
/// (`on_configured_path`; a tmux holder (`tmux`) when that cannot be told);
/// for another kind, a host process its plugin reported (`reported`), or,
/// while it has reported none since the worker started, any process of the
/// program it is named for (`program`), such as `kitty`. Its refusal says
/// whether its plugin answers (`answering`). None for any other holder, such
/// as another tmux server or a Kitty its plugin does not reach: that is judged
/// by its holder, as a terminal outside every host is.
fn unlisted_refusal<'a>(
    holders: &[u32],
    program: impl Fn(u32) -> Option<&'a str>,
    kinds: &[String],
    tmux_listener: impl FnOnce() -> std::io::Result<Option<u32>>,
    on_configured_path: impl Fn(u32) -> Option<bool>,
    reported: impl Fn(&str) -> Option<Vec<u32>>,
    answering: impl Fn(&str) -> bool,
) -> Option<Refusal> {
    let refusal = |kind: &str| {
        let kind = kind.to_owned();
        Some(if answering(&kind) {
            Refusal::UnlistedPane { kind }
        } else {
            Refusal::HostNotAnswering { kind }
        })
    };
    if kinds.iter().any(|kind| kind == vendetta_terminal::TMUX) {
        // tmux's server names itself `tmux: server`.
        let mut servers = holders.iter().copied().filter(|holder| {
            program(*holder).is_some_and(|name| name.starts_with(vendetta_terminal::TMUX))
        });
        match tmux_listener() {
            Ok(Some(server)) if holders.contains(&server) => {
                return refusal(vendetta_terminal::TMUX);
            }
            Ok(Some(_)) => {}
            // Nothing listens on the configured socket: its server may run on
            // with the file removed, which its plugin cannot reach either.
            Ok(None) if servers.any(|server| on_configured_path(server) != Some(false)) => {
                return Some(Refusal::NoTmuxListening);
            }
            Ok(None) => {}
            // Where its listener cannot be told, any tmux server is taken for it.
            Err(_) if servers.next().is_some() => return refusal(vendetta_terminal::TMUX),
            Err(_) => {}
        }
    }
    kinds
        .iter()
        .filter(|kind| *kind != vendetta_terminal::TMUX)
        .find(|kind| match reported(kind) {
            Some(hosts) => holders.iter().any(|holder| hosts.contains(holder)),
            None => holders
                .iter()
                .any(|holder| program(*holder) == Some(kind.as_str())),
        })
        .and_then(|kind| refusal(kind))
}

/// The process listening on `socket`, as the kernel recorded it when it
/// listened, whatever path or namespace it bound in; none when nothing
/// listens there, or the file is gone.
fn listener(socket: &Path) -> std::io::Result<Option<u32>> {
    let deadline = std::time::Instant::now() + LISTENER_BY;
    match vendetta_protocol_rt::bounded::connect(socket, deadline) {
        Ok(stream) => vendetta_protocol_rt::process::peer(&stream)
            .map(|(pid, _)| Some(pid))
            .map_err(std::io::Error::other),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// A host's pane as rule 2 needs it: its terminal, and the process that
/// started it, the host's server.
#[derive(Clone, Debug)]
struct PaneTerminal {
    id: String,
    window: String,
    tty: Option<Terminal>,
    server: u32,
    /// Its host's kind.
    kind: String,
    /// Whether its host's plugin answers; while it does not, what shows the
    /// pane is unknown.
    answers: bool,
    /// Whether its host shows through clients, as tmux does.
    clients: bool,
}

/// A viewport, and whether it is a client drawing in a terminal of its own,
/// not a window its host draws.
#[derive(Clone, Debug)]
struct Viewer {
    viewport: Viewport,
    client: bool,
}

/// A process whose terminal rule 2 judges.
#[derive(Clone, Copy, Debug)]
struct Watched {
    pid: u32,
    /// Whether it is a host's client, judged by the terminal it draws in.
    client: bool,
    /// Whether it is a client, or was followed to from one.
    behind: bool,
    /// The local ssh connections followed back to it.
    hops: usize,
}

/// Where a terminal that shows is looked at from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    /// This host, as long as the caller runs.
    Here,
    /// This host, by a client that shows it now.
    Client,
    /// Another host alone: it came in over ssh.
    Ssh,
}

/// What rule 2 finds of one terminal.
#[derive(Debug, PartialEq, Eq)]
enum Sight {
    /// It shows: over `ssh`, or on this host.
    Shown {
        ssh: bool,
    },
    Refused(Refusal),
    /// Only clients show it, by their processes: it shows while the terminal
    /// any of them draws in does, and is refused so while none does.
    Clients(Vec<u32>, Refusal),
    /// Process `pid` on another terminal draws it, after `hops` local ssh
    /// connections: it shows as that one's terminal does.
    As {
        pid: u32,
        hops: usize,
    },
}

/// What the rules read of this host.
trait Facts {
    /// The agent of this worker's that runs `pid`: rule 1.
    fn agent(&self, pid: u32) -> Option<(u32, String)>;
    /// The terminal `watched` is on, or as a client draws in.
    fn terminal(&self, watched: Watched) -> Option<Terminal>;
    /// The processes holding terminal `tty`, which `pid` is on.
    fn holders(&self, pid: u32, tty: Terminal) -> Vec<u32>;
    /// The refusal for a terminal `holders` hold that no listed pane matched.
    fn unlisted(&self, holders: &[u32]) -> Option<Refusal>;
    /// The session of `pid`, when `tty` is its controlling terminal.
    fn session(&self, pid: u32, tty: Terminal) -> Option<Session>;
    /// Whether `pid` belongs to a login that came in over ssh. One from this
    /// host is where the `ssh` that made it is.
    fn over_ssh(&self, pid: u32) -> bool;

    /// Whether `pid` is a process no agent runs.
    fn owners(&self, pid: u32) -> bool {
        pid > 1 && self.agent(pid).is_none()
    }
}

/// Who made a terminal session.
struct Session {
    ssh: Option<vendetta_protocol_rt::process::SshClient>,
    maker: Option<vendetta_protocol_rt::process::SessionMaker>,
    /// The user this worker runs as.
    user: u32,
}

/// The panes and viewports of every host, as one check judges them.
struct Hosts<'a, F> {
    panes: &'a [PaneTerminal],
    viewers: &'a [Viewer],
    facts: &'a F,
}

impl<F: Facts> Hosts<'_, F> {
    /// Rule 2 for one terminal, `tty`, which `watched` is on. A host's pane
    /// must be in a tab an owner's viewport shows (only that pane, when it
    /// zooms). A terminal a host draws but lists as no pane is a popup, which
    /// needs such a viewport of that host; behind a client it is one only
    /// where the host shows through clients (tmux), and elsewhere (Kitty) a
    /// window not listed yet. One no listed pane matches is refused as its
    /// host's plugin says; any other terminal needs every process holding it to be no
    /// agent's, and one whose holder cannot be read is judged by its session
    /// ([`hidden_holder`]). A viewport that is a window its host draws shows
    /// it; one that is a client does as its own terminal does ([`follow`]).
    fn sight(&self, watched: Watched, tty: Terminal) -> Sight {
        if let Some(pane) = self.panes.iter().find(|pane| pane.tty == Some(tty)) {
            return self.seen_by(pane, Refusal::HiddenPane, |viewport| {
                viewport.window == pane.window && (!viewport.zoomed || viewport.pane == pane.id)
            });
        }
        let holders = self.facts.holders(watched.pid, tty);
        if holders.is_empty() {
            let sight = hidden_holder(self.facts.session(watched.pid, tty), watched);
            return match sight {
                Sight::Shown { ssh } => Sight::Shown {
                    ssh: ssh || self.facts.over_ssh(watched.pid),
                },
                sight => sight,
            };
        }
        if let Some(host) = self
            .panes
            .iter()
            .find(|pane| holders.contains(&pane.server))
        {
            if watched.behind && !host.clients {
                let kind = host.kind.clone();
                return Sight::Refused(if host.answers {
                    Refusal::UnlistedPane { kind }
                } else {
                    Refusal::HostNotAnswering { kind }
                });
            }
            return self.seen_by(host, Refusal::NoViewer, |viewport| {
                self.panes
                    .iter()
                    .any(|pane| pane.id == viewport.pane && pane.server == host.server)
            });
        }
        // A pane of the configured tmux server no terminal plugin lists: what
        // shows it is unknown.
        if let Some(refusal) = self.facts.unlisted(&holders) {
            return Sight::Refused(refusal);
        }
        match holders.iter().find(|holder| !self.facts.owners(**holder)) {
            Some(pid) => Sight::Refused(Refusal::AgentTerminal { pid: *pid }),
            None => Sight::Shown {
                ssh: (holders.iter().chain([&watched.pid])).any(|pid| self.facts.over_ssh(*pid)),
            },
        }
    }

    /// What the owner's viewports that `shows` accepts make of `pane`, or of
    /// a popup of its host; refused as `unseen` while its host answers.
    fn seen_by(
        &self,
        pane: &PaneTerminal,
        unseen: Refusal,
        shows: impl Fn(&Viewport) -> bool,
    ) -> Sight {
        let mut clients = Vec::new();
        for Viewer { viewport, client } in self.viewers {
            if viewport.hidden || !shows(viewport) || !self.facts.owners(viewport.pid) {
                continue;
            }
            if !client {
                return Sight::Shown { ssh: false };
            }
            clients.push(viewport.pid);
        }
        Sight::Clients(
            clients,
            if pane.answers {
                unseen
            } else {
                Refusal::HostNotAnswering {
                    kind: pane.kind.clone(),
                }
            },
        )
    }
}

/// Rule 2 for terminal `tty`, whose holder cannot be read, by the session
/// `watched` is in, when `tty` is that session's. One an ssh connection from
/// another host made shows, and one from this host as the terminal of the
/// `ssh` process that made it does, so an agent's `ssh localhost` is still an
/// agent's. Behind a client, one shows too when another user's process made
/// the session, as root's login service does, or one outside this PID
/// namespace, as a container's host does; a maker on a terminal of its own, as
/// `sudo` is, is judged by that one instead. Any other is refused: it cannot
/// be told.
fn hidden_holder(session: Option<Session>, watched: Watched) -> Sight {
    use vendetta_protocol_rt::process::{SessionMaker, SshClient};
    let hops = watched.hops;
    let Some(Session { ssh, maker, user }) = session else {
        return Sight::Refused(Refusal::UnknownTerminal);
    };
    match (ssh, maker) {
        (Some(SshClient::Remote), _) => Sight::Shown { ssh: true },
        (Some(SshClient::Local(Some(pid))), _) if hops < SSH_HOPS => Sight::As {
            pid,
            hops: hops + 1,
        },
        (Some(SshClient::Local(_)), _) => Sight::Refused(Refusal::LocalSsh),
        (None, Some(SessionMaker::Outside)) if watched.behind => Sight::Shown { ssh: false },
        (
            None,
            Some(SessionMaker::Process {
                pid,
                user: Some(by),
                terminal,
            }),
        ) if watched.behind && by != user => {
            if terminal {
                Sight::As { pid, hops }
            } else {
                Sight::Shown { ssh: false }
            }
        }
        _ => Sight::Refused(Refusal::UnknownTerminal),
    }
}

/// How many terminals deep rule 2 looks, each showing the one before: more
/// than anyone nests. One deeper counts as not shown.
const DEPTH: usize = 8;

/// Rules 1 and 2 from process `pid` on: whether its terminal shows by itself,
/// or through clients and ssh connections to one that does. The nearest are
/// judged first and each terminal once, so clients that only show each other
/// show nothing. One that shows on this host and over ssh is on this host.
fn follow<F: Facts>(pid: u32, hosts: &Hosts<'_, F>) -> Result<Seat, Refusal> {
    let mut judged = HashSet::new();
    let mut level = vec![Watched {
        pid,
        client: false,
        behind: false,
        hops: 0,
    }];
    // Why the caller's terminal is refused, and the first client behind it.
    let (mut refusal, mut unseen) = (None, None);
    let mut ssh = false;
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for watched in level {
            let found = if let Some((pid, provider)) = hosts.facts.agent(watched.pid) {
                Sight::Refused(Refusal::Agent { pid, provider })
            } else {
                match hosts.facts.terminal(watched) {
                    Some(tty) if !judged.insert(tty) => continue,
                    Some(tty) => hosts.sight(watched, tty),
                    None if watched.client => Sight::Refused(Refusal::UnknownTerminal),
                    None => Sight::Refused(Refusal::NoTerminal),
                }
            };
            let why = match found {
                Sight::Shown { ssh: true } => {
                    ssh = true;
                    continue;
                }
                Sight::Shown { ssh: false } if watched.behind => return Ok(Seat::Client),
                Sight::Shown { ssh: false } => return Ok(Seat::Here),
                Sight::Refused(why) => why,
                Sight::Clients(clients, why) => {
                    next.extend(clients.into_iter().map(|pid| Watched {
                        pid,
                        client: true,
                        behind: true,
                        ..watched
                    }));
                    why
                }
                Sight::As { pid, hops } => {
                    next.push(Watched {
                        pid,
                        client: false,
                        hops,
                        ..watched
                    });
                    continue;
                }
            };
            let first = if watched.behind {
                &mut unseen
            } else {
                &mut refusal
            };
            first.get_or_insert(why);
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    if ssh {
        return Ok(Seat::Ssh);
    }
    Err(match (refusal, unseen) {
        (Some(_), Some(why)) => Refusal::UnseenClient(Box::new(why)),
        (Some(why), None) => why,
        // Only an ssh connection was found, back to a terminal judged already.
        (None, _) => Refusal::LocalSsh,
    })
}

/// One connection's caller, as the owner: checked at its first owner call,
/// and again at each later one until granted; kept once granted.
pub struct Gate {
    pid: u32,
    start: String,
    granted: AtomicBool,
    /// Where its terminal was last seen from.
    seat: Mutex<Option<Seat>>,
    /// A check was answered [`Refusal::Starting`] since [`Gate::take_starting`].
    starting: AtomicBool,
}

impl Gate {
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            start: vendetta_protocol_rt::process::process_start(pid),
            granted: AtomicBool::new(false),
            seat: Mutex::new(None),
            starting: AtomicBool::new(false),
        }
    }

    /// Whether a check since the last call here was answered [`Refusal::Starting`]: what
    /// was refused for it is to be asked again.
    pub fn take_starting(&self) -> bool {
        self.starting.swap(false, Ordering::AcqRel)
    }

    /// Rule 1, for a caller the worker can place.
    fn placed(&self, processes: &Processes) -> Result<(), Refusal> {
        // Asked first: a harness declared after it is known to the look below.
        let undeclared = crate::agents::harness_plugins::undeclared();
        if let Some((pid, provider)) = agent_among(self.pid, processes) {
            return Err(Refusal::Agent { pid, provider });
        }
        if undeclared && !self.scheduler() {
            return Err(self.starting());
        }
        Ok(())
    }

    /// The answer while the worker cannot tell yet, which [`Self::take_starting`] reports.
    pub fn starting(&self) -> Refusal {
        self.starting.store(true, Ordering::Release);
        Refusal::Starting
    }

    fn alive(&self) -> bool {
        !self.start.is_empty()
            && vendetta_protocol_rt::process::process_start(self.pid) == self.start
    }

    /// Rule 1 alone: no agent of this worker's runs the caller.
    pub fn not_agent(&self) -> Result<(), Refusal> {
        if !self.alive() {
            return Err(Refusal::Gone);
        }
        self.placed(&crate::agents::discovery::processes())
    }

    /// Whether the caller is the schedule worker of this state directory, as
    /// its record says.
    pub fn scheduler(&self) -> bool {
        self.alive() && vendetta_scheduler::is_worker(self.pid)
    }

    /// Rules 1 and 2.
    pub fn owner(&self, terminals: &Terminals) -> Result<(), Refusal> {
        if self.granted.load(Ordering::Acquire) {
            return Ok(());
        }
        if !self.alive() {
            return Err(Refusal::Gone);
        }
        let processes = crate::agents::discovery::processes();
        self.placed(&processes)?;
        let seat = shown(self.pid, &processes, terminals)?;
        *self.seat.lock().unwrap() = Some(seat);
        self.granted.store(true, Ordering::Release);
        Ok(())
    }

    /// Whether the terminal of a caller that passed [`Self::owner`] is one that
    /// came in over ssh. Another client may show it since, so it is judged again
    /// each time; as it was last seen while nothing shows it.
    pub fn over_ssh(&self, terminals: &Terminals) -> bool {
        let last = *self.seat.lock().unwrap();
        if last == Some(Seat::Here) {
            return false;
        }
        let processes = crate::agents::discovery::processes();
        let now = shown(self.pid, &processes, terminals).ok().or(last);
        *self.seat.lock().unwrap() = now;
        !matches!(now, Some(Seat::Here | Seat::Client))
    }
}

/// How many local ssh hops back rule 2 follows to a terminal it can judge.
const SSH_HOPS: usize = 3;

/// The programs whose logins come from another host, by the start of their names.
const REMOTE_LOGINS: [&str; 4] = ["sshd", "mosh-server", "tailscaled", "dropbear"];

/// Whether `pid` runs under one of [`REMOTE_LOGINS`], or in an environment one
/// left it. This worker shows no terminal, whatever it was started from.
fn remote_login(pid: u32, processes: &Processes, environment: impl Fn(u32) -> Vec<u8>) -> bool {
    let this = std::process::id();
    if pid == this {
        return false;
    }
    let mut current = pid;
    for _ in 0..128 {
        if current == this {
            break;
        }
        let Some((parent, name)) = processes.get(&current) else {
            break;
        };
        if REMOTE_LOGINS.iter().any(|login| name.starts_with(login)) {
            return true;
        }
        if *parent <= 1 || *parent == current {
            break;
        }
        current = *parent;
    }
    environment(pid)
        .split(|byte| *byte == 0)
        .any(|entry| entry.starts_with(b"SSH_CONNECTION="))
}

/// This host as one check reads it.
struct Now<'a> {
    terminals: &'a Terminals,
    processes: &'a Processes,
    /// What the hosts answered: each is asked once, however many terminals
    /// the check judges.
    asked: Asked,
}

impl Facts for Now<'_> {
    fn agent(&self, pid: u32) -> Option<(u32, String)> {
        agent_among(pid, self.processes)
    }

    fn terminal(&self, watched: Watched) -> Option<Terminal> {
        if watched.client {
            vendetta_protocol_rt::process::input_terminal(watched.pid)
        } else {
            vendetta_protocol_rt::process::controlling_terminal(watched.pid)
        }
    }

    fn holders(&self, pid: u32, tty: Terminal) -> Vec<u32> {
        vendetta_protocol_rt::process::terminal_holders(pid, tty)
    }

    fn unlisted(&self, holders: &[u32]) -> Option<Refusal> {
        unlisted_terminal(self.terminals, holders, self.processes, &self.asked)
    }

    fn session(&self, pid: u32, tty: Terminal) -> Option<Session> {
        use vendetta_protocol_rt::process;
        (process::controlling_terminal(pid) == Some(tty)).then(|| Session {
            ssh: process::ssh_client(pid),
            maker: process::session_maker(pid),
            user: process::uid(),
        })
    }

    fn over_ssh(&self, pid: u32) -> bool {
        use vendetta_protocol_rt::process::{self, SshClient};
        let mut current = pid;
        for _ in 0..=SSH_HOPS {
            match process::ssh_client(current) {
                Some(SshClient::Local(Some(client))) => current = client,
                Some(_) => return true,
                None => {
                    return remote_login(current, self.processes, |pid| {
                        process::environment(pid).unwrap_or_default()
                    });
                }
            }
        }
        true
    }
}

/// Every host's panes and viewports now.
fn listed(terminals: &Terminals, processes: &Processes) -> (Vec<PaneTerminal>, Vec<Viewer>) {
    let (mut panes, mut viewers) = (Vec::new(), Vec::new());
    for listing in terminals.listings() {
        viewers.extend(listing.viewports.into_iter().map(|viewport| Viewer {
            viewport,
            client: listing.persistent,
        }));
        panes.extend(listing.panes.into_iter().map(|pane| PaneTerminal {
            tty: vendetta_protocol_rt::process::controlling_terminal(pane.pid),
            server: processes.get(&pane.pid).map_or(0, |(parent, _)| *parent),
            id: pane.id,
            window: pane.window,
            kind: listing.kind.clone(),
            answers: listing.answers,
            clients: listing.persistent,
        }));
    }
    (panes, viewers)
}

/// Rule 2 for `pid`.
fn shown(pid: u32, processes: &Processes, terminals: &Terminals) -> Result<Seat, Refusal> {
    let tty =
        vendetta_protocol_rt::process::controlling_terminal(pid).ok_or(Refusal::NoTerminal)?;
    let began = std::time::Instant::now();
    let (mut panes, mut viewers) = listed(terminals, processes);
    // A pane of a terminal the shared inventory has not found yet would read
    // as a terminal outside every host: unless the caller's is a listed pane,
    // the terminals are found again, once for every check begun before.
    if !panes.iter().any(|pane| pane.tty == Some(tty)) {
        terminals.rediscover_since(began);
        (panes, viewers) = listed(terminals, processes);
    }
    follow(
        pid,
        &Hosts {
            panes: &panes,
            viewers: &viewers,
            facts: &Now {
                terminals,
                processes,
                asked: Asked::default(),
            },
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol_rt::process::{SessionMaker, SshClient};

    /// Terminal `device` of the host's own device file system.
    fn host(device: u64) -> Terminal {
        Terminal {
            device,
            files: Some(1),
        }
    }

    /// A pane of a Kitty for server 20, and of a tmux server for any other.
    fn pane(id: &str, window: &str, tty: u64, server: u32) -> PaneTerminal {
        let clients = server != 20;
        PaneTerminal {
            id: id.into(),
            window: window.into(),
            tty: Some(host(tty)),
            server,
            kind: if clients { "tmux" } else { "kitty" }.into(),
            answers: true,
            clients,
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
    /// The configured tmux server, whose plugin does not answer.
    const CONFIGURED_TMUX: u32 = 50;
    const OWNER_CLIENT: u32 = 30;

    /// The process whose terminal is judged.
    const CALLER: u32 = 7777;
    /// The user the worker runs as.
    const ME: u32 = 1000;

    /// The processes of a host, as the rules read them.
    #[derive(Clone, Default)]
    struct World {
        terminals: HashMap<u32, Terminal>,
        holders: HashMap<Terminal, Vec<u32>>,
        /// By its process: the ssh connection it is on, and what made it.
        sessions: HashMap<u32, (Option<SshClient>, Option<SessionMaker>)>,
        /// The processes of logins that came in over ssh.
        ssh: HashSet<u32>,
    }

    impl World {
        /// The caller on `tty`, held by `holders`.
        fn of(tty: u64, holders: &[u32]) -> Self {
            Self::default().on(CALLER, tty, holders)
        }

        /// And `pid` on `tty`, held by `holders`.
        fn on(self, pid: u32, tty: u64, holders: &[u32]) -> Self {
            self.at(pid, host(tty), holders)
        }

        fn at(mut self, pid: u32, tty: Terminal, holders: &[u32]) -> Self {
            self.terminals.insert(pid, tty);
            self.holders.insert(tty, holders.to_vec());
            self
        }

        /// And `pid` in a terminal whose holder cannot be read, in a session
        /// of it that `ssh` and `maker` say who made.
        fn hidden(mut self, pid: u32, ssh: Option<SshClient>, maker: Option<SessionMaker>) -> Self {
            self.sessions.insert(pid, (ssh, maker));
            self.on(pid, 5000 + u64::from(pid), &[])
        }

        /// And `pid` in a login that came in over ssh.
        fn by_ssh(mut self, pid: u32) -> Self {
            self.ssh.insert(pid);
            self
        }

        fn check(&self, panes: &[PaneTerminal], viewports: &[Viewport]) -> Result<(), Refusal> {
            self.seat(panes, viewports).map(|_| ())
        }

        fn seat(&self, panes: &[PaneTerminal], viewports: &[Viewport]) -> Result<Seat, Refusal> {
            let viewers: Vec<Viewer> = viewports
                .iter()
                .map(|viewport| Viewer {
                    viewport: viewport.clone(),
                    client: !viewport.window.starts_with("t:"),
                })
                .collect();
            follow(
                CALLER,
                &Hosts {
                    panes,
                    viewers: &viewers,
                    facts: self,
                },
            )
        }
    }

    impl Facts for World {
        fn agent(&self, pid: u32) -> Option<(u32, String)> {
            (pid == AGENT).then(|| (AGENT, "claude".into()))
        }

        fn terminal(&self, watched: Watched) -> Option<Terminal> {
            self.terminals.get(&watched.pid).copied()
        }

        fn holders(&self, _: u32, tty: Terminal) -> Vec<u32> {
            self.holders.get(&tty).cloned().unwrap_or_default()
        }

        fn unlisted(&self, holders: &[u32]) -> Option<Refusal> {
            holders
                .contains(&CONFIGURED_TMUX)
                .then(|| not_answering("tmux"))
        }

        fn session(&self, pid: u32, _: Terminal) -> Option<Session> {
            let (ssh, maker) = self.sessions.get(&pid)?;
            Some(Session {
                ssh: ssh.clone(),
                maker: maker.clone(),
                user: ME,
            })
        }

        fn over_ssh(&self, pid: u32) -> bool {
            self.ssh.contains(&pid)
        }
    }

    fn not_answering(kind: &str) -> Refusal {
        Refusal::HostNotAnswering { kind: kind.into() }
    }

    /// The check of a caller on `tty`, held by `holders`; the owner's client
    /// draws in a plain terminal of its own.
    fn check(tty: u64, viewports: &[Viewport], holders: &[u32]) -> Result<(), Refusal> {
        World::of(tty, holders)
            .on(OWNER_CLIENT, 900, &[400])
            .check(&panes(), viewports)
    }

    /// Refused, as the client that shows the caller's terminal does not: `why`.
    fn unseen(why: Refusal) -> Result<(), Refusal> {
        Err(Refusal::UnseenClient(Box::new(why)))
    }

    /// The check of a caller in %1 of window @1, which the owner's client
    /// shows and `others` are more viewports beside.
    fn through(world: &World, others: &[Viewport]) -> Result<(), Refusal> {
        let mut viewports = vec![viewport(OWNER_CLIENT, "@1", "%1", false)];
        viewports.extend_from_slice(others);
        world
            .clone()
            .on(CALLER, 101, &[10])
            .check(&panes(), &viewports)
    }

    /// The owner's client drawing in `tty`, held by `holders`; client 31 in a
    /// plain terminal.
    fn drawing(tty: u64, holders: &[u32]) -> World {
        World::default()
            .on(31, 901, &[400])
            .on(OWNER_CLIENT, tty, holders)
    }

    /// A Kitty's tab 1, holding window `k:20_1`, shown or `hidden`.
    fn tab(hidden: bool) -> Viewport {
        Viewport {
            hidden,
            ..viewport(2001, "t:20_1", "k:20_1", false)
        }
    }

    #[test]
    fn a_client_shows_its_window_while_its_own_terminal_shows() {
        // In a pane of window @2, which nobody shows, then an owner's client does.
        let outer = [viewport(31, "@2", "%3", false)];
        let in_pane = drawing(103, &[10]);
        assert_eq!(through(&in_pane, &[]), unseen(Refusal::HiddenPane));
        assert_eq!(through(&in_pane, &outer), Ok(()));
        // In a popup of the server: over a client that shows, and none other.
        let in_popup = drawing(150, &[10]);
        assert_eq!(through(&in_popup, &[]), unseen(Refusal::NoViewer));
        assert_eq!(through(&in_popup, &outer), Ok(()));
        // In a Kitty window: the tab shown, and one behind it.
        let in_kitty = drawing(201, &[20]);
        assert_eq!(through(&in_kitty, &[tab(false)]), Ok(()));
        assert_eq!(
            through(&in_kitty, &[tab(true)]),
            unseen(Refusal::HiddenPane)
        );
        // In a terminal outside every host, an agent's, and the configured
        // tmux server's while its plugin does not answer.
        assert_eq!(through(&drawing(900, &[400]), &[]), Ok(()));
        assert_eq!(
            through(&drawing(900, &[AGENT]), &[]),
            unseen(Refusal::AgentTerminal { pid: AGENT })
        );
        assert_eq!(
            through(&drawing(900, &[CONFIGURED_TMUX]), &[]),
            unseen(not_answering("tmux"))
        );
    }

    #[test]
    fn a_terminal_is_over_ssh_unless_one_on_this_host_shows_it() {
        // Its own: held by a login's program, in one, or by an sshd not read.
        let seat = |world: World| world.seat(&panes(), &[]);
        let plain = || World::of(500, &[400]);
        assert_eq!(seat(plain()), Ok(Seat::Here));
        assert_eq!(seat(plain().by_ssh(400)), Ok(Seat::Ssh));
        assert_eq!(seat(plain().by_ssh(CALLER)), Ok(Seat::Ssh));
        let hidden = |ssh| World::default().hidden(CALLER, Some(ssh), None);
        assert_eq!(seat(hidden(SshClient::Remote)), Ok(Seat::Ssh));
        // From this host, it is where that ssh is.
        let from = || hidden(SshClient::Local(Some(60))).on(60, 901, &[400]);
        assert_eq!(seat(from()), Ok(Seat::Here));
        assert_eq!(seat(from().by_ssh(60)), Ok(Seat::Ssh));

        // A pane, by the clients that show it.
        let pane = || drawing(900, &[400]).on(CALLER, 101, &[10]);
        let clients = |pids: &[u32]| {
            let shows = pids.iter().map(|pid| viewport(*pid, "@1", "%1", false));
            shows.collect::<Vec<_>>()
        };
        let shown = |world: World, pids: &[u32]| world.seat(&panes(), &clients(pids));
        assert_eq!(shown(pane(), &[OWNER_CLIENT]), Ok(Seat::Client));
        assert_eq!(
            shown(pane().by_ssh(OWNER_CLIENT), &[OWNER_CLIENT]),
            Ok(Seat::Ssh)
        );
        assert_eq!(
            shown(pane().by_ssh(OWNER_CLIENT), &[OWNER_CLIENT, 31]),
            Ok(Seat::Client)
        );
        // What the server was started from says nothing of who looks.
        assert_eq!(
            shown(pane().by_ssh(CALLER).by_ssh(10), &[OWNER_CLIENT]),
            Ok(Seat::Client)
        );
        assert_eq!(
            World::of(201, &[20])
                .by_ssh(CALLER)
                .seat(&panes(), &[tab(false)]),
            Ok(Seat::Here)
        );
    }

    #[test]
    fn a_login_from_another_host_is_known_by_its_server_or_what_it_left() {
        let this = std::process::id();
        let processes: Processes = [
            (100, (1, "sshd")),
            (101, (100, "sshd-session")),
            (102, (101, "bash")),
            (110, (1, "mosh-server")),
            (111, (110, "bash")),
            (120, (1, "tmux: server")),
            (121, (120, "bash")),
            (this, (102, "a-worker")),
            (131, (this, "bash")),
            (132, (this, "bash")),
        ]
        .into_iter()
        .map(|(pid, (parent, name))| (pid, (parent, name.to_owned())))
        .collect();
        let left = |pid| match pid {
            120 | 131 => b"A=1\0SSH_CONNECTION=192.0.2.7 5 192.0.2.1 22\0".to_vec(),
            _ => b"OLD_SSH_CONNECTION=x\0".to_vec(),
        };
        let over_ssh = [100, 101, 102, 110, 111, 120, 131, 121, this, 132]
            .map(|pid| remote_login(pid, &processes, left));
        assert_eq!(
            over_ssh,
            [[true; 5], [true, true, false, false, false]].concat()[..]
        );
    }

    #[test]
    fn a_kitty_window_not_listed_yet_shows_no_client() {
        let not_listed = || Refusal::UnlistedPane {
            kind: "kitty".into(),
        };
        // Terminal 250 is Kitty's and no window of its listing, with an
        // ordinary window in front.
        assert_eq!(
            through(&drawing(250, &[20]), &[tab(false)]),
            unseen(not_listed())
        );
        // Nor one `sudo` runs there.
        let by_sudo = World::default()
            .hidden(OWNER_CLIENT, None, made_by(500, 0, true))
            .on(500, 250, &[20]);
        assert_eq!(through(&by_sudo, &[tab(false)]), unseen(not_listed()));
        // A caller there is in the chooser's overlay, over the window shown.
        assert_eq!(check(250, &[tab(false)], &[20]), Ok(()));
        assert_eq!(check(250, &[tab(true)], &[20]), Err(Refusal::NoViewer));
    }

    #[test]
    fn a_pane_of_a_host_that_does_not_answer_is_refused_so() {
        // Its panes are those it listed last, and no viewport is.
        let mut panes = panes();
        for pane in &mut panes {
            pane.answers = pane.kind != "kitty";
        }
        let silent = |tty| World::of(tty, &[20]).check(&panes, &[]);
        assert_eq!(silent(201), Err(not_answering("kitty")));
        assert_eq!(silent(250), Err(not_answering("kitty")));
        let client = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        for tty in [201, 250] {
            assert_eq!(
                drawing(tty, &[20])
                    .on(CALLER, 101, &[10])
                    .check(&panes, &client),
                unseen(not_answering("kitty"))
            );
        }
    }

    #[test]
    fn a_client_whose_terminal_cannot_be_read_shows_nothing() {
        let unknown = || unseen(Refusal::UnknownTerminal);
        let nowhere = World::default().on(31, 901, &[400]);
        assert_eq!(through(&nowhere, &[]), unknown());
        assert_eq!(through(&drawing(900, &[]), &[]), unknown());
        // Another client of the window still does.
        let other = [viewport(31, "@1", "%1", false)];
        assert_eq!(through(&nowhere, &other), Ok(()));
    }

    /// Process `pid` of `user` made the session, on a `terminal` itself or not.
    #[allow(clippy::unnecessary_wraps)]
    fn made_by(pid: u32, user: u32, terminal: bool) -> Option<SessionMaker> {
        Some(SessionMaker::Process {
            pid,
            user: Some(user),
            terminal,
        })
    }

    #[test]
    fn a_client_whose_holder_cannot_be_read_is_judged_by_what_made_its_session() {
        let unknown = || unseen(Refusal::UnknownTerminal);
        let client = |maker| World::default().hidden(OWNER_CLIENT, None, maker);
        // Root's login service, another user's sshd, and a container's host.
        assert_eq!(through(&client(made_by(500, 0, false)), &[]), Ok(()));
        assert_eq!(through(&client(made_by(500, 1001, false)), &[]), Ok(()));
        assert_eq!(through(&client(Some(SessionMaker::Outside)), &[]), Ok(()));
        // This user's own, one whose user cannot be read, and none.
        assert_eq!(through(&client(made_by(500, ME, false)), &[]), unknown());
        assert_eq!(through(&client(made_by(500, ME, true)), &[]), unknown());
        let nobodys = Some(SessionMaker::Process {
            pid: 500,
            user: None,
            terminal: false,
        });
        assert_eq!(through(&client(nobodys), &[]), unknown());
        assert_eq!(through(&client(None), &[]), unknown());
        // A caller's own terminal is not shown so.
        for maker in [made_by(500, 0, false), Some(SessionMaker::Outside)] {
            let caller = World::default().hidden(CALLER, None, maker);
            assert_eq!(caller.check(&panes(), &[]), Err(Refusal::UnknownTerminal));
        }
    }

    #[test]
    fn a_client_sudo_runs_shows_as_sudos_own_terminal_does() {
        let sudo = |pid, tty| {
            World::default()
                .hidden(OWNER_CLIENT, None, made_by(pid, 0, true))
                .on(pid, tty, &[20])
        };
        assert_eq!(through(&sudo(500, 201), &[tab(false)]), Ok(()));
        assert_eq!(
            through(&sudo(500, 201), &[tab(true)]),
            unseen(Refusal::HiddenPane)
        );
        assert_eq!(
            through(&sudo(AGENT, 201), &[tab(false)]),
            unseen(Refusal::Agent {
                pid: AGENT,
                provider: "claude".into()
            })
        );
        // From a login of root's.
        let login = World::default()
            .hidden(OWNER_CLIENT, None, made_by(500, 0, true))
            .hidden(500, None, made_by(501, 0, false));
        assert_eq!(through(&login, &[]), Ok(()));
    }

    #[test]
    fn a_containers_terminal_is_no_pane_of_the_same_number() {
        let inside = |device| Terminal {
            device,
            files: Some(2),
        };
        let client = |device, maker| {
            World::default()
                .hidden(OWNER_CLIENT, None, maker)
                .at(OWNER_CLIENT, inside(device), &[])
        };
        // Numbered as %3 of window @2, which nobody shows, and as the Kitty
        // window shown.
        let outside = || Some(SessionMaker::Outside);
        assert_eq!(through(&client(103, outside()), &[]), Ok(()));
        assert_eq!(
            through(&client(201, None), &[tab(false)]),
            unseen(Refusal::UnknownTerminal)
        );
    }

    /// Panes %0..%`count` on ttys 100.., each alone in window @N of server 10.
    fn row(count: u64) -> Vec<PaneTerminal> {
        (0..count)
            .map(|at| pane(&format!("%{at}"), &format!("@{at}"), 100 + at, 10))
            .collect()
    }

    /// Client 3000+N shows window @N.
    fn shows(at: u64) -> Viewport {
        viewport(
            3000 + at as u32,
            &format!("@{at}"),
            &format!("%{at}"),
            false,
        )
    }

    #[test]
    fn a_chain_of_clients_shows_as_its_last_does() {
        // Client N draws in pane N+1; the last in a plain terminal, or nowhere.
        let chain = |length: u64, ends: bool| {
            let viewports: Vec<Viewport> = (0..length).map(shows).collect();
            let mut world = World::of(100, &[10]);
            for next in 1..length {
                world = world.on(3000 + next as u32 - 1, 100 + next, &[10]);
            }
            if ends {
                world = world.on(3000 + length as u32 - 1, 900, &[400]);
            }
            world.check(&row(length), &viewports)
        };
        assert_eq!(chain(2, true), Ok(()));
        assert_eq!(chain(2, false), unseen(Refusal::HiddenPane));
        // As deep as the bound, and one deeper.
        let deepest = DEPTH as u64 - 1;
        assert_eq!(chain(deepest, true), Ok(()));
        assert_eq!(chain(deepest + 1, true), unseen(Refusal::HiddenPane));
    }

    #[test]
    fn clients_that_only_show_each_other_show_nothing() {
        // Two servers, 10 and 11, each with a client in the other's window.
        let mut panes = row(2);
        panes[1].server = 11;
        let ring = World::of(100, &[10])
            .on(3000, 101, &[11])
            .on(3001, 100, &[10]);
        assert_eq!(
            ring.check(&panes, &[shows(0), shows(1)]),
            unseen(Refusal::HiddenPane)
        );
        // A client in the window it shows.
        let own = World::of(100, &[10]).on(3000, 100, &[10]);
        assert_eq!(own.check(&panes, &[shows(0)]), Err(Refusal::HiddenPane));
        // One of the ring shown by a client from outside it.
        let outside = [shows(0), shows(1), viewport(31, "@1", "%1", false)];
        assert_eq!(ring.on(31, 900, &[400]).check(&panes, &outside), Ok(()));
    }

    #[test]
    fn a_client_over_ssh_shows_as_the_other_end_does() {
        let over = |client| World::default().hidden(OWNER_CLIENT, Some(client), None);
        assert_eq!(through(&over(SshClient::Remote), &[]), Ok(()));
        assert_eq!(
            through(&over(SshClient::Local(None)), &[]),
            unseen(Refusal::LocalSsh)
        );
        // From this host, in window @2, unseen and then seen.
        let from = |pid, tty| {
            over(SshClient::Local(Some(pid)))
                .on(pid, tty, &[10])
                .on(31, 901, &[400])
        };
        let outer = [viewport(31, "@2", "%3", false)];
        assert_eq!(through(&from(500, 103), &[]), unseen(Refusal::HiddenPane));
        assert_eq!(through(&from(500, 103), &outer), Ok(()));
        // An agent's is no one's, wherever it is.
        assert_eq!(
            through(&from(AGENT, 103), &outer),
            unseen(Refusal::Agent {
                pid: AGENT,
                provider: "claude".into()
            })
        );
        // In the very window the client shows.
        assert_eq!(through(&from(500, 102), &[]), unseen(Refusal::HiddenPane));
    }

    #[test]
    fn a_pane_in_a_shown_window_is_the_owners() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(101, &viewports, &[]), Ok(()));
        assert_eq!(check(102, &viewports, &[]), Ok(()));
    }

    #[test]
    fn a_detached_window_is_not() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(103, &viewports, &[10]), Err(Refusal::HiddenPane));
        assert_eq!(check(103, &[], &[10]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_zoomed_window_shows_only_its_pane() {
        let viewports = [viewport(OWNER_CLIENT, "@1", "%1", true)];
        assert_eq!(check(101, &viewports, &[]), Ok(()));
        assert_eq!(check(102, &viewports, &[]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_window_only_an_agents_client_shows_is_not() {
        let viewports = [viewport(AGENT, "@1", "%1", false)];
        assert_eq!(check(101, &viewports, &[]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_background_kitty_tab_is_not() {
        let mut background = viewport(2002, "t:20_2", "k:20_2", false);
        background.hidden = true;
        let viewports = [viewport(2001, "t:20_1", "k:20_1", false), background];
        assert_eq!(check(201, &viewports, &[20]), Ok(()));
        assert_eq!(check(202, &viewports, &[20]), Err(Refusal::HiddenPane));
    }

    #[test]
    fn a_popup_needs_an_owners_client_of_its_server() {
        let owner = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(check(150, &owner, &[10]), Ok(()));
        assert_eq!(check(150, &[], &[10]), Err(Refusal::NoViewer));
        let agents = [viewport(AGENT, "@1", "%1", false)];
        assert_eq!(check(150, &agents, &[10]), Err(Refusal::NoViewer));
        // A client of another server does not show this one's popups.
        let kitty = [viewport(2001, "t:20_1", "k:20_1", false)];
        assert_eq!(check(150, &kitty, &[10]), Err(Refusal::NoViewer));
    }

    #[test]
    fn a_terminal_no_pane_matches_is_refused_as_its_server_says() {
        // The configured tmux server's, its plugin down: no pane of it listed, shown or not.
        let shown = [viewport(OWNER_CLIENT, "@1", "%1", false)];
        assert_eq!(
            check(500, &shown, &[CONFIGURED_TMUX]),
            Err(Refusal::HostNotAnswering {
                kind: "tmux".into()
            })
        );
        assert_eq!(
            check(500, &[], &[CONFIGURED_TMUX]),
            Err(Refusal::HostNotAnswering {
                kind: "tmux".into()
            })
        );
        // Another tmux server, or a terminal, outside every host is still its holder's.
        assert_eq!(check(500, &[], &[400]), Ok(()));
    }

    /// Holders 40 (the tmux server listening on the configured socket), 41
    /// (the configured tmux server, its socket file removed), 44 (a tmux
    /// server on another socket), 45 (a tmux server whose sockets cannot be
    /// read), 42 (the Kitty its plugin reported), 46 (a Kitty it did not),
    /// 43 (`alacritty`). Kitty's plugin has named hosts unless `unheard`.
    fn unlisted(
        holders: &[u32],
        kinds: &[&str],
        listener: std::io::Result<Option<u32>>,
        answering: &[&str],
    ) -> Option<Refusal> {
        unlisted_heard(holders, kinds, listener, answering, true)
    }

    fn unlisted_heard(
        holders: &[u32],
        kinds: &[&str],
        listener: std::io::Result<Option<u32>>,
        answering: &[&str],
        heard: bool,
    ) -> Option<Refusal> {
        let kinds: Vec<String> = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        unlisted_refusal(
            holders,
            |pid| match pid {
                40 | 41 | 44 | 45 => Some("tmux: server"),
                42 | 46 => Some("kitty"),
                43 => Some("alacritty"),
                _ => None,
            },
            &kinds,
            || listener,
            |pid| match pid {
                40 | 41 => Some(true),
                45 => None,
                _ => Some(false),
            },
            |kind| (kind == "kitty" && heard).then(|| vec![42]),
            |kind| answering.contains(&kind),
        )
    }

    #[test]
    fn a_silent_plugin_is_named_within_one_line_of_a_narrow_terminal() {
        let words = format!("owner_only: {}", not_answering("kitty"));
        assert!(words[..78].contains("is not answering; try again shortly"));
    }

    #[test]
    fn an_unlisted_terminal_a_configured_terminal_draws_is_refused_as_its_plugin_answers() {
        let tmux = || Refusal::HostNotAnswering {
            kind: "tmux".into(),
        };
        let kitty_down = Some(Refusal::HostNotAnswering {
            kind: "kitty".into(),
        });
        // A Kitty its plugin reported: the plugin not found, or found and
        // listing no such window.
        assert_eq!(unlisted(&[42], &["kitty"], Ok(None), &[]), kitty_down);
        assert_eq!(
            unlisted(&[42], &["kitty"], Ok(None), &["kitty"]),
            Some(Refusal::UnlistedPane {
                kind: "kitty".into()
            })
        );
        // A Kitty its plugin never reported, as one not listening for it,
        // another kind, or one not configured: judged by its holder.
        assert_eq!(unlisted(&[46], &["kitty"], Ok(None), &["kitty"]), None);
        assert_eq!(unlisted(&[46], &["kitty"], Ok(None), &[]), None);
        // Its plugin has named no host since the worker started, as while it
        // starts: any Kitty is refused until it does.
        assert_eq!(
            unlisted_heard(&[46], &["kitty"], Ok(None), &[], false),
            kitty_down
        );
        assert_eq!(
            unlisted_heard(&[43], &["kitty"], Ok(None), &[], false),
            None
        );
        assert_eq!(unlisted(&[42], &["tmux"], Ok(None), &[]), None);
        assert_eq!(unlisted(&[43], &["kitty", "tmux"], Ok(Some(40)), &[]), None);
        // tmux: the configured socket's listener; another server is not it.
        assert_eq!(unlisted(&[40], &["tmux"], Ok(Some(40)), &[]), Some(tmux()));
        assert_eq!(unlisted(&[44], &["tmux"], Ok(Some(40)), &[]), None);
        // None listening: the configured server with its file removed is
        // refused, and one that cannot be told apart from it; a server on
        // another socket is not.
        assert_eq!(
            unlisted(&[41], &["tmux"], Ok(None), &[]),
            Some(Refusal::NoTmuxListening)
        );
        assert_eq!(
            unlisted(&[45], &["tmux"], Ok(None), &[]),
            Some(Refusal::NoTmuxListening)
        );
        assert_eq!(unlisted(&[44], &["tmux"], Ok(None), &[]), None);
        // Its listener unknown: any tmux server is refused.
        let unknown = || Err(std::io::Error::other("cannot tell"));
        assert_eq!(unlisted(&[44], &["tmux"], unknown(), &[]), Some(tmux()));
        assert_eq!(unlisted(&[42], &["tmux"], unknown(), &[]), None);
    }

    #[test]
    fn a_terminal_outside_every_host_is_its_holders() {
        assert_eq!(check(300, &[], &[400]), Ok(()));
        assert_eq!(
            check(300, &[], &[400, AGENT]),
            Err(Refusal::AgentTerminal { pid: AGENT })
        );
        assert_eq!(check(300, &[], &[]), Err(Refusal::UnknownTerminal));
    }

    #[test]
    fn an_ssh_terminal_is_judged_by_where_its_connection_comes_from() {
        let over = |client| World::default().hidden(CALLER, Some(client), None);
        let check = |world: World| world.check(&panes(), &[]);
        assert_eq!(check(over(SshClient::Remote)), Ok(()));
        assert_eq!(check(over(SshClient::Local(None))), Err(Refusal::LocalSsh));
        // From this host, the ssh process's own standing decides.
        let local = |pid| over(SshClient::Local(Some(pid))).on(pid, 901, &[400]);
        assert_eq!(check(local(500)), Ok(()));
        assert_eq!(
            check(local(AGENT)),
            Err(Refusal::Agent {
                pid: AGENT,
                provider: "claude".into()
            })
        );
        // Through as many as are followed, and one more.
        let through = |hops: u32| {
            let mut world = over(SshClient::Local(Some(500)));
            for hop in 1..hops {
                let next = SshClient::Local(Some(500 + hop));
                world = world.hidden(499 + hop, Some(next), None);
            }
            check(world.on(499 + hops, 901, &[400]))
        };
        assert_eq!(through(SSH_HOPS as u32), Ok(()));
        assert_eq!(through(SSH_HOPS as u32 + 1), Err(Refusal::LocalSsh));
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
