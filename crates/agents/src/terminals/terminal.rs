//! The boundary between the agent core and the terminals that show agents.
//!
//! The core finds, identifies, and controls agents on its own. Terminals only answer
//! where an agent is shown and what can be done there: their panes, the project
//! sessions that hold them, typed input, screen capture, and placing a launch.
//! [`Terminals`] is every terminal this user has, each behind `vendetta_terminal::Backend`;
//! the core's launch rules (`crate::agents::launch`) run on top. Agents outside every
//! terminal need none of this.
use crate::{
    agents::discovery::Agent,
    agents::history::Entry,
    agents::master_start::{Guard, Receipt},
};
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_terminal::{Backend, client};

pub use vendetta_terminal::{
    Input as Typed, KeyPress, LaunchDestination, LaunchReceipt, PaneProcess, Pin, Screen, Session,
    TerminalRef, Viewport, is_shell,
};

/// How long [`Terminal::launched`] asks again, and how often.
const LAUNCH_ROOT: Duration = Duration::from_secs(2);
const LAUNCH_ROOT_RETRY: Duration = Duration::from_millis(100);

/// A terminal pane with the agents the core placed in it.
pub type Pane = vendetta_terminal::Pane<Agent>;

/// Input pinned to one pane's exact process. Each call rechecks that the
/// process still owns the pane before anything is typed.
pub trait Input: Send {
    fn submit(&self, text: &str) -> Result<()>;
    fn key(&self, key: KeyPress) -> Result<()>;
    /// Text typed as one paste, with no Enter after it.
    fn paste(&self, text: &str) -> Result<()>;
}

/// The terminals of `socket`, or of the tmux server this process runs in.
pub fn open(socket: Option<PathBuf>) -> Result<Arc<Terminals>> {
    Ok(Arc::new(Terminals::new(resolve_socket(socket)?)))
}

/// The terminals of an already resolved `socket`.
pub fn at(socket: &Path) -> Arc<Terminals> {
    Arc::new(Terminals::new(socket.to_owned()))
}

/// Every terminal of this user ([`vendetta_terminal::client::Terminals`]), with the
/// worker's own rules: where launches go, and the [`Terminal`] the launch rules
/// run on.
#[derive(Clone)]
pub struct Terminals(client::Terminals);

impl std::ops::Deref for Terminals {
    type Target = client::Terminals;

    fn deref(&self) -> &client::Terminals {
        &self.0
    }
}

impl Terminals {
    pub fn new(socket: PathBuf) -> Self {
        let local = local_tmux(&socket);
        Self(client::Terminals::new(
            socket,
            client::Settings {
                default_kind: Box::new(|| crate::agents::terminal::default_terminal().to_owned()),
                raise: Box::new(|pid| {
                    let _ = crate::terminals::desktop::focus_window(pid);
                }),
                discover: !vendetta_base::harnesses::in_process(),
                expected: Box::new(crate::agents::terminal::expected),
                local,
            },
        ))
    }

    /// These terminals, sending launches with no place to follow to `kind`.
    pub fn preferring(&self, kind: Option<String>) -> Self {
        Self(self.0.preferring(kind))
    }

    fn destination_terminal(
        &self,
        destination: &LaunchDestination<'_>,
    ) -> Result<Arc<dyn Backend>> {
        self.0.destination_terminal(destination)
    }
}

pub use client::{pinned, resolve_socket};

/// A test process (`harnesses::serve_in_process`) reaches tmux in this
/// process, never the terminals the owner runs.
fn local_tmux(socket: &Path) -> Vec<Arc<dyn Backend>> {
    if !vendetta_base::harnesses::in_process() {
        return Vec::new();
    }
    vec![Arc::new(vendetta_tmux::Tmux {
        socket: socket.to_owned(),
    })]
}

pub trait Terminal: Send + Sync {
    /// The terminal's own address. It scopes the Master, Personal Hub, and the
    /// launches the scheduler makes into this terminal.
    fn socket(&self) -> &Path;

    /// The current terminal lifetime; placed agents carry it as their server.
    fn server_key(&self) -> Result<String>;

    /// Whether launches here get no terminal ([`super::headless::Headless`]).
    fn headless(&self) -> bool {
        false
    }

    /// Every pane, without agents placed into them yet.
    fn panes(&self) -> Result<Vec<Pane>>;

    /// Project sessions, with the terminal lifetime they were read in.
    fn sessions(&self) -> Result<(String, Vec<Session>)>;

    /// The last `lines` lines of a pane's screen and scrollback; with 0, its
    /// screen alone.
    fn capture(&self, pane: &Pane, lines: u32) -> Result<String>;

    /// A pane's visible screen with its text attributes.
    fn screen(&self, pane: &Pane) -> Result<Screen>;

    /// An opaque record that changes whenever someone types into pane `id`
    /// of `server` or the clients showing `pane`, or their last input, change.
    fn input_activity(&self, server: &str, id: &str, pane: &Pane) -> Result<String>;

    /// An opaque fingerprint of every pane's input revision.
    fn input_revisions(&self) -> String;

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>>;

    /// The project a launch destination names, checked against the live terminal.
    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String>;

    /// Start `command` in a fresh pane of the destination's project. The core
    /// has already checked and fenced the launch; the terminal only places it.
    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    /// The live process the pane at `location` was started with.
    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt>;

    /// The process `receipt`'s launch started: what the launch itself read,
    /// else looked up, again for a moment while the lookup fails.
    fn launched(&self, receipt: &LaunchReceipt) -> Result<Receipt> {
        if let Some(process) = &receipt.process {
            return Ok(Receipt {
                target: receipt.target.clone(),
                server: receipt.server_key.clone(),
                pane_pid: process.pid,
                pane_start: process.start.clone(),
            });
        }
        let deadline = Instant::now() + vendetta_protocol::timer("LAUNCH_ROOT", LAUNCH_ROOT);
        loop {
            match self.master_receipt(&receipt.location()) {
                Err(_) if Instant::now() < deadline => std::thread::sleep(LAUNCH_ROOT_RETRY),
                found => return found,
            }
        }
    }

    /// Settle a starting Master once its agent is discovered.
    fn observe_master_start(&self, server: &str, panes: &[Pane]) {
        crate::agents::launch::observe_master_start(self, server, panes)
    }

    fn launch_agent(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        choice: &crate::agents::harnesses::Choice,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::agents::launch::agent(self, provider, cwd, destination, choice, arguments)
    }

    fn launch_profile(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::agents::session_profiles::Profile,
        choice: &crate::agents::harnesses::Choice,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::agents::launch::profile(self, provider, cwd, destination, profile, choice, arguments)
    }

    /// Start an agent for a schedule, resuming `session_id` when given.
    fn schedule_launch(
        &self,
        provider: &str,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        crate::agents::launch::scheduled(self, provider, cwd, session, arguments, session_id)
    }

    fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::agents::launch::command(self, cwd, destination, command)
    }

    fn launch_master_command(
        &self,
        guard: &Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::agents::launch::master_command(self, guard, project, cwd, destination, command)
    }

    /// Reopen an exited conversation from history.
    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt> {
        crate::agents::launch::restore(self, entry)
    }

    /// Prove an idle agent can be restored exactly before it is stopped, and
    /// with `persist`, record what restoring it needs.
    fn validate_idle_restore(
        &self,
        entry: &Entry,
        pane_pid: u32,
        pane_start: &str,
        persist: bool,
    ) -> Result<()> {
        crate::agents::launch::validate_idle_restore(entry, pane_pid, pane_start, persist)
    }
}

impl Terminal for Terminals {
    fn socket(&self) -> &Path {
        self.0.socket()
    }

    fn server_key(&self) -> Result<String> {
        self.0.server_key()
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        self.0.panes()
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        self.0.sessions()
    }

    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt> {
        // Back in the kind of terminal it ran in, wherever new launches go now.
        let kind = vendetta_terminal::server_kind(&entry.server).map(str::to_owned);
        if kind.as_deref() == Some(super::headless::KIND) {
            return crate::agents::launch::restore(&super::headless::Headless(self), entry);
        }
        crate::agents::launch::restore(&self.preferring(kind), entry)
    }

    fn schedule_launch(
        &self,
        provider: &str,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        use crate::agents::launch::{kept_headless, scheduled};
        if session_id.is_some_and(|id| kept_headless(provider, id)) {
            let headless = super::headless::Headless(self);
            return scheduled(&headless, provider, cwd, session, arguments, session_id);
        }
        scheduled(self, provider, cwd, session, arguments, session_id)
    }

    fn capture(&self, pane: &Pane, lines: u32) -> Result<String> {
        self.0.capture(pane, lines)
    }

    fn screen(&self, pane: &Pane) -> Result<Screen> {
        self.0.screen(pane)
    }

    fn input_activity(&self, server: &str, id: &str, pane: &Pane) -> Result<String> {
        self.0.input_activity(server, id, pane)
    }

    fn input_revisions(&self) -> String {
        self.0.input_revisions()
    }

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>> {
        Ok(Box::new(PinnedPane {
            terminals: self.clone(),
            pin: pinned(pane)?,
        }))
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        self.destination_terminal(destination)?
            .launch_project(destination)
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        vendetta_base::settings::person::refuse_host("a launch")?;
        vendetta_base::settings::sandboxes::refuse_clone(cwd)?;
        self.destination_terminal(&destination)?
            .place(cwd, destination, command)
    }

    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt> {
        let root = self.terminal_of(&location.server)?.root(location)?;
        Ok(Receipt {
            target: root.target,
            server: root.server,
            pane_pid: root.pane_pid,
            pane_start: root.pane_start,
        })
    }
}

/// Typed input pinned to one pane's exact process.
struct PinnedPane {
    terminals: Terminals,
    pin: Pin,
}

impl Input for PinnedPane {
    fn submit(&self, text: &str) -> Result<()> {
        self.terminals
            .type_into(&self.pin, &Typed::Submit(text.to_owned()))
    }

    fn key(&self, key: KeyPress) -> Result<()> {
        self.terminals.type_into(&self.pin, &Typed::Key(key))
    }

    fn paste(&self, text: &str) -> Result<()> {
        self.terminals
            .type_into(&self.pin, &Typed::Paste(text.to_owned()))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn panes() -> Vec<Pane> {
        (0..3)
            .map(|i| Pane {
                server: "test,1".into(),
                session: "$1".into(),
                session_name: "project".into(),
                managed_project: None,
                attached: true,
                activity: 1,
                window: format!("@{}", i / 2),
                window_index: i / 2,
                window_name: format!("tab {}", i / 2),
                window_active: i == 0,
                id: format!("%{i}"),
                index: i % 2,
                active: i % 2 == 0,
                pid: 100 + i,
                command: "fish".into(),
                title: "Terminal title".into(),
                title_fixed: false,
                cwd: "/tmp/project".into(),
                dead: false,
                program: None,
                agents: vec![],
            })
            .collect()
    }

    #[test]
    fn a_launch_that_read_its_process_is_not_looked_up_again() {
        let terminals = Terminals::new("/nonexistent/socket".into());
        let receipt = LaunchReceipt {
            target: "$1:@2.%3".into(),
            server_key: "/nonexistent/socket,1,2,boot".into(),
            launch_token: None,
            process: Some(PaneProcess {
                pid: 42,
                start: "7".into(),
            }),
        };
        let found = terminals.launched(&receipt).unwrap();
        assert_eq!(
            (found.target, found.server, found.pane_pid, found.pane_start),
            (receipt.target, receipt.server_key, 42, "7".into())
        );
    }

    pub fn master_pane() -> Pane {
        Pane {
            server: String::new(),
            session: "$1".into(),
            session_name: "configured-master".into(),
            managed_project: None,
            attached: false,
            activity: 0,
            window: "@1".into(),
            window_index: 0,
            window_name: "Master".into(),
            window_active: true,
            id: "%1".into(),
            index: 0,
            active: true,
            pid: 100,
            command: "fish".into(),
            dead: false,
            program: None,
            title: "Master".into(),
            title_fixed: false,
            cwd: vendetta_protocol_rt::master_directory()
                .to_string_lossy()
                .into_owned(),
            agents: vec![],
        }
    }
}
