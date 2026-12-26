//! What a terminal or multiplexer provides to Vendetta, in neutral terms.
//!
//! A terminal owns panes: it lists them, reads and types into them, and launches
//! new ones. A viewport is where the owner is looking: it can show a pane or a
//! popup. tmux and Kitty each provide both; the core works out at runtime how
//! they nest. Nothing here knows about agents, and no terminal knows another.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod client;
pub mod key;
pub mod keys;
pub mod program;
pub mod rpc;

pub use key::KeyPress;

pub use vendetta_protocol::pane::*;

/// Where a launch goes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Existing { server: String, session_id: String },
    New { name: String },
}

/// [`Destination`], borrowed.
pub enum LaunchDestination<'a> {
    Existing {
        server: &'a str,
        session_id: &'a str,
    },
    New {
        name: &'a str,
    },
}

impl LaunchDestination<'_> {
    pub fn owned(&self) -> Destination {
        match self {
            Self::Existing { server, session_id } => Destination::Existing {
                server: (*server).to_owned(),
                session_id: (*session_id).to_owned(),
            },
            Self::New { name } => Destination::New {
                name: (*name).to_owned(),
            },
        }
    }
}

impl Destination {
    pub fn borrowed(&self) -> LaunchDestination<'_> {
        match self {
            Self::Existing { server, session_id } => {
                LaunchDestination::Existing { server, session_id }
            }
            Self::New { name } => LaunchDestination::New { name },
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LaunchReceipt {
    pub target: String,
    pub server_key: String,
    pub launch_token: Option<String>,
    /// The pane's process, where the terminal read it as it started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<PaneProcess>,
}

/// A pane's process, identified by pid and start time together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneProcess {
    pub pid: u32,
    pub start: String,
}

impl LaunchReceipt {
    pub fn location(&self) -> TerminalRef {
        TerminalRef::new(self.server_key.clone(), self.target.clone())
    }
}

/// A project session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    /// The lifetime it belongs to; [`Backend::sessions`] callers may fill it in.
    #[serde(default)]
    pub server: String,
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub attached_clients: u32,
    pub activity: u64,
}

/// The process a pane was started with, identified by pid and start time.
#[derive(Debug, Serialize, Deserialize)]
pub struct Root {
    pub target: String,
    pub server: String,
    pub pane_pid: u32,
    pub pane_start: String,
}

/// A pane's visible screen, a line for each row it shows, and its cursor.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Screen {
    pub text: String,
    pub width: u16,
    pub height: u16,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub cursor_visible: bool,
    /// The title the pane's program set, as of this screen and whatever the
    /// owner named the pane; absent from a terminal that does not tell it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One place the owner can be looking in a terminal: a tmux client, a Kitty window.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Viewport {
    /// What names it to this terminal. Kinds other than tmux prefix their own.
    pub id: String,
    /// The terminal process behind it, which places it in an outer terminal.
    pub pid: u32,
    /// The pane it shows.
    pub pane: String,
    pub session: String,
    pub session_name: String,
    pub window: String,
    /// Grows when it is used; only comparable within one terminal.
    pub activity: u64,
    pub width: u16,
    pub height: u16,
    /// Its terminal type, when known.
    pub terminal: String,
    /// The device of the pane it shows, when known.
    pub pane_tty: String,
    /// Whether its tab shows that pane alone, as tmux's zoom and Kitty's stack
    /// layout do, rather than every pane of the tab.
    #[serde(default)]
    pub zoomed: bool,
    /// Whether its terminal shows another tab now, or another window in its
    /// place, as a Kitty window in a tab its OS window does not show or
    /// behind another in a stacked tab; what it shows is out of sight.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// A pane to type into, pinned to the process it started with.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub location: TerminalRef,
    pub pid: u32,
    pub start: String,
}

impl Pin {
    /// Whether `pane` is still this pinned pane.
    pub fn matches<A>(&self, pane: &Pane<A>) -> bool {
        pane.server == self.location.server
            && Some(pane.id.as_str()) == self.location.pane()
            && pane.pid == self.pid
            && !pane.dead
    }
}

/// What to type.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Key(KeyPress),
    /// Bracketed if the pane asked for that; nothing more is pressed.
    Paste(String),
    /// Bracketed if the pane asked for that, then Enter in the same burst.
    Submit(String),
}

/// A terminal is one plugin process, whatever number of servers or terminal
/// processes it serves. Everything is exact: a location names one lifetime,
/// and a location of another lifetime is refused, never reinterpreted.
pub trait Backend: Send + Sync {
    /// This terminal's kind, as [`server_kind`] reads it from identities.
    fn kind(&self) -> String;

    /// Whether panes outlive the terminal the owner closes, so a launch with
    /// no viewport still makes sense. Its viewports are then clients, each in
    /// the terminal on its process's standard input, not windows of its own.
    fn persistent(&self) -> bool;

    /// The current lifetime; placed agents carry it as their server.
    fn server_key(&self) -> Result<String>;

    /// Every pane.
    fn panes(&self) -> Result<Vec<Pane>>;

    /// The server identity of every host process this terminal knows, though
    /// it could not list one's panes just now.
    fn hosts(&self) -> Result<Vec<String>> {
        Ok(vec![self.server_key()?])
    }

    /// Project sessions, with the lifetime they were read in.
    fn sessions(&self) -> Result<(String, Vec<Session>)>;

    /// The last `lines` lines of a pane's screen and scrollback; with 0, its
    /// screen alone, as its program drew it, however far a viewer scrolled
    /// back. An error when it cannot be read, never an empty screen: what is
    /// typed into the pane is decided by it.
    fn capture(&self, pane: &TerminalRef, lines: u32) -> Result<String>;

    /// A pane's visible screen with its text attributes; refused when
    /// `viewer_tty` is that pane's own terminal, a mirror of itself.
    fn screen(&self, pane: &TerminalRef, viewer_tty: Option<&str>) -> Result<Screen>;

    /// An opaque record that changes whenever someone types into pane `pane`
    /// of `server` or who shows it at `shown` changes, read in one go. One
    /// line: it goes into activity keys, which hold no control character.
    fn input_activity(&self, server: &str, pane: &str, shown: &TerminalRef) -> Result<String>;

    /// An opaque fingerprint of every pane's input revision.
    fn input_revisions(&self) -> String;

    /// Type into a pinned pane; refused if its process is not the pinned one.
    fn input(&self, pin: &Pin, input: &Input) -> Result<()>;

    /// The project a launch destination names, checked against the live terminal.
    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String>;

    /// Start `command` in a fresh pane of the destination's project's Agents.
    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    /// The live process the pane at `location` was started with.
    fn root(&self, location: &TerminalRef) -> Result<Root>;

    /// Every viewport, most useful first when the terminal can say.
    fn viewports(&self) -> Result<Vec<Viewport>>;

    /// The viewport process `pid` runs in, given an explicit one or found from
    /// that process; `None` when it runs in none of this terminal's.
    fn current_viewport(&self, viewport: Option<&str>, pid: u32) -> Result<Option<String>>;

    /// The pane process `pid` runs in.
    fn current_pane(&self, pid: u32) -> Result<Option<String>>;

    /// Whether graphics a process in a pane draws reach the terminal.
    fn graphics_pass(&self) -> Result<bool>;

    /// Show `location` in a viewport. With none, make it what this terminal would
    /// show next; [`Backend::attach_command`] then shows it in a plain terminal.
    fn open(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()>;

    /// Show the pane at `location` in a viewport, as [`Backend::open`] does: its
    /// tab zoomed on it, or with every pane of the tab laid out and it in focus.
    fn zoom(&self, viewport: Option<&str>, location: &TerminalRef, zoomed: bool) -> Result<()>;

    /// Size the pane at `location` to `width`×`height`, alone in its tab, so a
    /// preview of that size shows it whole. Only a tab this terminal owns for
    /// agents changes, one no viewport shows or only `viewport`, the chooser's
    /// own, which it holds until [`Backend::unfit`]; elsewhere, or on a terminal
    /// that cannot size a pane, it does nothing.
    fn fit(
        &self,
        viewport: Option<&str>,
        location: &TerminalRef,
        width: u16,
        height: u16,
    ) -> Result<()> {
        let _ = (viewport, location, width, height);
        Ok(())
    }

    /// Put back the tab at `location` that [`Backend::fit`] held for the
    /// chooser's own viewport: sized to its viewports again and, with `rezoom`,
    /// showing the pane it showed. A tab it never held stays as it is.
    fn unfit(&self, location: &TerminalRef, rezoom: bool) -> Result<()> {
        let _ = (location, rezoom);
        Ok(())
    }

    /// A new ordinary project session with a shell in `cwd`.
    fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef>;

    /// Rename a session, tab, or pane title.
    fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()>;

    /// Close a session, tab, or pane.
    fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()>;

    /// Run `command` floating over a viewport until it exits.
    fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()>;

    /// The terminal's own chooser, in a viewport.
    fn native_chooser(&self, viewport: Option<&str>) -> Result<()>;

    /// Pane IDs the owner focused, newest first.
    fn recent_panes(&self) -> Result<Vec<String>>;

    /// A command showing `location` from inside another terminal; `None` when
    /// this terminal's panes cannot be shown elsewhere.
    fn attach_command(&self, location: &TerminalRef) -> Result<Option<Vec<String>>>;

    /// Where process `pid`, started at `start`, is shown, for its hook's
    /// record: by `terminal`, its terminal variables as its hook ran
    /// (`NAME=value`), when given, since it may have exited since.
    fn placement(&self, pid: u32, start: &str, terminal: &[String]) -> Result<Option<Placement>>;

    /// A desktop-wide `key` for `action`, pressed while the desktop window of
    /// process `window` has focus: handled there as this terminal's own key, running
    /// `program`. False when that window is none of this terminal's.
    fn shortcut(
        &self,
        _window: u32,
        _key: &str,
        _action: &str,
        _program: &[String],
    ) -> Result<bool> {
        Ok(false)
    }

    /// Float `command` over the focused desktop window, whatever it is; false
    /// when this terminal cannot.
    fn float(&self, _command: &[String]) -> Result<bool> {
        Ok(false)
    }
}

/// Where a hook's process runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Placement {
    pub server: String,
    pub session: String,
    pub pane: String,
    pub project: String,
    pub tab: String,
    /// Whether Vendetta launched it, when its pane's root is exactly that process.
    pub managed: Option<bool>,
}

/// An absolute socket path with its links resolved, whether or not it exists yet.
pub fn canonical_socket(socket: &Path) -> Result<std::path::PathBuf> {
    let absolute;
    let socket = if socket.is_absolute() {
        socket
    } else {
        absolute = std::env::current_dir()?.join(socket);
        absolute.as_path()
    };
    if let Ok(path) = std::fs::canonicalize(socket) {
        return Ok(path);
    }
    let parent = socket.parent().context("Missing socket parent")?;
    let name = socket.file_name().context("Missing socket filename")?;
    // A folder that does not exist yet, as when tmux has never run, resolves
    // nothing: no server can be there, and a host need not have one.
    Ok(std::fs::canonicalize(parent)
        .unwrap_or_else(|_| parent.to_owned())
        .join(name))
}

pub fn validate_session(name: &str, cwd: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.chars().any(char::is_control) && !name.contains(':'),
        "Enter a session name without colons or control characters"
    );
    ensure!(
        Path::new(cwd).is_absolute() && !cwd.chars().any(char::is_control),
        "Give the folder's full path, starting with /"
    );
    ensure!(Path::new(cwd).is_dir(), "{cwd} is not an existing folder");
    Ok(())
}

/// The name a `session:window.pane` location gives its session, tab, and pane.
pub fn split_target(target: &str) -> Result<(&str, Option<&str>, Option<&str>)> {
    let Some((session, rest)) = target.split_once(':') else {
        return Ok((target, None, None));
    };
    ensure!(!session.is_empty(), "Invalid terminal target");
    match rest.rsplit_once('.') {
        Some((window, pane)) => Ok((session, Some(window), Some(pane))),
        None => Ok((session, Some(rest).filter(|w| !w.is_empty()), None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_in_a_missing_folder_still_has_a_name() {
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let missing = root.join("never-ran/default");
        assert_eq!(canonical_socket(&missing).unwrap(), missing);
        let present = root.join("default");
        assert_eq!(canonical_socket(&present).unwrap(), present);
    }

    #[test]
    fn a_namespace_outlives_its_server() {
        assert_eq!(
            server_namespace("/tmp/tmux-1/default,1,2,uuid"),
            "/tmp/tmux-1/default"
        );
        assert_eq!(server_namespace("kitty:/tmp/k.sock-9,9,2,uuid"), "kitty:");
        assert_eq!(server_namespace(""), "");
    }

    #[test]
    fn identities_name_their_kind() {
        assert_eq!(server_kind("/tmp/tmux-1000/default,1,2,3"), Some(TMUX));
        assert_eq!(server_kind("kitty:/tmp/k.sock,1,2,3"), Some("kitty"));
        assert_eq!(server_kind(""), None);
    }

    #[test]
    fn targets_split_from_the_right() {
        assert_eq!(
            split_target("$1:@2.%3").unwrap(),
            ("$1", Some("@2"), Some("%3"))
        );
        assert_eq!(split_target("$1:@2").unwrap(), ("$1", Some("@2"), None));
        assert_eq!(split_target("$1").unwrap(), ("$1", None, None));
    }

    #[test]
    fn a_pin_refuses_a_restarted_pane() {
        let pane: Pane = Pane {
            server: "s,1".into(),
            session: "$1".into(),
            session_name: "p".into(),
            managed_project: None,
            attached: true,
            activity: 0,
            window: "@1".into(),
            window_index: 0,
            window_name: "w".into(),
            window_active: true,
            id: "%1".into(),
            index: 0,
            active: true,
            pid: 7,
            command: "fish".into(),
            title: "t".into(),
            title_fixed: false,
            cwd: "/".into(),
            dead: false,
            program: None,
            agents: vec![],
        };
        let pin = Pin {
            location: pane.location(),
            pid: 7,
            start: "1".into(),
        };
        assert!(pin.matches(&pane));
        let mut restarted = pane.clone();
        restarted.pid = 8;
        assert!(!pin.matches(&restarted));
        let mut dead = pane;
        dead.dead = true;
        assert!(!pin.matches(&dead));
    }
}
