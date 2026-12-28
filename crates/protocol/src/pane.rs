//! A host's pane tree in neutral terms (docs/hosts.md): panes, the sessions,
//! tabs, and panes they name, and server identities. Hosts serve them; the
//! worker and clients read them.
use serde::{Deserialize, Serialize};

/// The kind of host a server identity belongs to. tmux identities start with
/// the socket's absolute path; every other host prefixes its kind.
pub fn server_kind(server: &str) -> Option<&str> {
    if server.starts_with('/') {
        Some(TMUX)
    } else {
        server.split_once(':').map(|(kind, _)| kind)
    }
}

pub const TMUX: &str = "tmux";

/// `(address, pid, start, boot)` of a server identity.
pub fn server_parts(server: &str) -> Option<(&str, u32, &str, Option<&str>)> {
    let (prefix, last) = server.rsplit_once(',')?;
    let (prefix, start, boot) = if last.parse::<u64>().is_ok() {
        (prefix, last, None)
    } else {
        let (prefix, start) = prefix.rsplit_once(',')?;
        (prefix, start, Some(last))
    };
    start.parse::<u64>().ok()?;
    let (address, pid) = prefix.rsplit_once(',')?;
    (!address.is_empty()).then_some((address, pid.parse().ok()?, start, boot))
}

/// What a server identity keeps across the server's lifetimes: a tmux socket's
/// path, or for hosts whose address dies with them, their kind.
pub fn server_namespace(server: &str) -> &str {
    match server_kind(server) {
        Some(TMUX) | None => server_parts(server).map_or(server, |(socket, ..)| socket),
        Some(kind) => &server[..=kind.len()],
    }
}

/// One pane of a host's tree, with whatever its caller places in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pane<A = ()> {
    pub server: String,
    pub session: String,
    pub session_name: String,
    pub managed_project: Option<String>,
    pub attached: bool,
    pub activity: u64,
    pub window: String,
    pub window_index: u32,
    pub window_name: String,
    pub window_active: bool,
    pub id: String,
    pub index: u32,
    pub active: bool,
    pub pid: u32,
    pub command: String,
    pub title: String,
    /// The host keeps this title whatever the pane's program sets, as after
    /// it was renamed there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_fixed: bool,
    pub cwd: String,
    pub dead: bool,
    /// What the program in front reports of itself with OSC 7501, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<ProgramStatus>,
    #[serde(default = "Vec::new")]
    pub agents: Vec<A>,
}

/// A program's state as it reports it (OSC 7501, the Program Status Protocol).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramWait {
    Permission,
    Question,
    Auth,
}

/// The record a pane's program reports, the most urgent of its records, with
/// the process that reported it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProgramStatus {
    pub state: ProgramState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ProgramWait>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// Its program identifier (`app`), inherited from a parent record.
    #[serde(default)]
    pub app: String,
    /// Untrusted text, free of control characters.
    #[serde(default)]
    pub title: String,
    /// Untrusted text, free of control characters.
    #[serde(default)]
    pub msg: String,
    /// The process in front of the pane when the record last changed.
    pub pid: u32,
    pub start: String,
    pub updated_ms: i64,
}

impl<A> Pane<A> {
    pub fn location(&self) -> TerminalRef {
        TerminalRef::new(
            self.server.clone(),
            format!("{}:{}.{}", self.session, self.window, self.id),
        )
    }

    /// The real project session is authoritative, including after renames.
    pub fn project(&self) -> &str {
        &self.session_name
    }

    /// The same pane carrying agents of another type, none placed yet.
    pub fn empty<B>(self) -> Pane<B> {
        Pane {
            server: self.server,
            session: self.session,
            session_name: self.session_name,
            managed_project: self.managed_project,
            attached: self.attached,
            activity: self.activity,
            window: self.window,
            window_index: self.window_index,
            window_name: self.window_name,
            window_active: self.window_active,
            id: self.id,
            index: self.index,
            active: self.active,
            pid: self.pid,
            command: self.command,
            title: self.title,
            title_fixed: self.title_fixed,
            cwd: self.cwd,
            dead: self.dead,
            program: self.program,
            agents: Vec::new(),
        }
    }
}

pub fn is_shell(command: &str) -> bool {
    matches!(
        command
            .rsplit('/')
            .next()
            .unwrap_or(command)
            .trim_start_matches('-'),
        "sh" | "bash" | "dash" | "zsh" | "fish" | "ksh" | "mksh" | "tcsh" | "csh" | "nu"
    )
}

/// A session, tab, or pane of one host's lifetime: `session`,
/// `session:window`, or `session:window.pane`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalRef {
    pub server: String,
    pub target: String,
}

impl TerminalRef {
    pub fn new(server: String, target: String) -> Self {
        Self { server, target }
    }

    /// The pane this names, when it names one.
    pub fn pane(&self) -> Option<&str> {
        self.target.rsplit_once('.').map(|(_, pane)| pane)
    }
}

/// What a confirmed action on a tree row applies to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Session,
    Window,
    Pane,
}

/// Whether two server identities name the same server across its lifetimes.
pub fn same_server(left: &str, right: &str) -> bool {
    !left.is_empty() && server_namespace(left) == server_namespace(right)
}
