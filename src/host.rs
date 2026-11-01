//! The boundary between the agent core and the terminals that show agents.
//!
//! The core finds, identifies, and controls agents on its own. Hosts only answer
//! where an agent is shown and what can be done there: their panes, the project
//! sessions that hold them, typed input, screen capture, and placing a launch.
//! [`Hosts`] is every host this user has, each behind `muxscope_host::Backend`;
//! the core's launch rules (`crate::launch`) run on top. Agents outside every
//! host need none of this.
use crate::{
    codex::Agent,
    history::Entry,
    master_start::{Guard, Receipt},
};
use anyhow::{Context, Result, ensure};
use crossterm::event::KeyEvent;
use muxscope_host::Backend;
use muxscope_protocol::Provider;
use muxscope_tmux::Tmux;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) use muxscope_host::{
    Input as Typed, KeyPress, LaunchDestination, LaunchReceipt, Pin, Scope, Screen, Session,
    TerminalRef, Viewport, is_shell, validate_session,
};

/// A host pane with the agents the core placed in it.
pub(crate) type Pane = muxscope_host::Pane<Agent>;

/// Input pinned to one pane's exact process. Each call rechecks that the
/// process still owns the pane before anything is typed.
pub(crate) trait Input {
    fn submit(&self, text: &str) -> Result<()>;
    fn key(&self, key: KeyEvent) -> Result<()>;
}

/// Pin `pane` to the process it runs now.
pub(crate) fn pinned(pane: &Pane) -> Result<Pin> {
    let start = muxscope_protocol::process::process_start(pane.pid);
    ensure!(
        !pane.dead && !start.is_empty(),
        "The preview pane has closed."
    );
    Ok(Pin {
        location: pane.location(),
        pid: pane.pid,
        start,
    })
}

/// The hosts of `socket`, or of the tmux server this process runs in.
pub(crate) fn open(socket: Option<PathBuf>) -> Result<Arc<Hosts>> {
    Ok(Arc::new(Hosts::new(Tmux::new(socket)?.socket)))
}

/// The hosts of an already resolved `socket`.
pub(crate) fn at(socket: &Path) -> Arc<Hosts> {
    Arc::new(Hosts::new(socket.to_owned()))
}

/// Every host of this user. `socket` scopes the Master, Personal Hub, and the
/// launches the scheduler makes; a launch with no project yet goes to the first.
#[derive(Clone)]
pub(crate) struct Hosts {
    socket: PathBuf,
    backends: Vec<Arc<dyn Backend>>,
}

impl Hosts {
    pub(crate) fn new(socket: PathBuf) -> Self {
        let tmux = Tmux {
            socket: socket.clone(),
        };
        Self {
            socket,
            backends: vec![Arc::new(tmux)],
        }
    }

    /// The first host, where a launch goes without a place to follow.
    pub(crate) fn default_host(&self) -> Result<&Arc<dyn Backend>> {
        self.backends.first().context("No terminal host is running")
    }

    /// The host of a server identity; identities of no running host are refused.
    pub(crate) fn host_of(&self, server: &str) -> Result<&Arc<dyn Backend>> {
        let kind = muxscope_host::server_kind(server).context("This has no terminal to act on")?;
        self.backends
            .iter()
            .find(|backend| backend.kind() == kind)
            .with_context(|| format!("The {kind} host is not running"))
    }

    /// The host of a viewport ID: tmux clients are device paths, others say.
    fn host_of_viewport(&self, viewport: &str) -> Result<&Arc<dyn Backend>> {
        self.host_of(viewport)
    }

    /// The sessions of the host of `server`.
    pub(crate) fn sessions_of(&self, server: &str) -> Result<Vec<Session>> {
        Ok(self.host_of(server)?.sessions()?.1)
    }

    pub(crate) fn screen_at(&self, location: &TerminalRef) -> Result<Screen> {
        self.host_of(&location.server)?.screen(location)
    }

    pub(crate) fn type_into(&self, pin: &Pin, what: &Typed) -> Result<()> {
        self.host_of(&pin.location.server)?.input(pin, what)
    }

    pub(crate) fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()> {
        self.host_of(&location.server)?
            .rename(scope, location, name)
    }

    pub(crate) fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()> {
        self.host_of(&location.server)?.close(scope, location)
    }

    /// Show `location` in `viewport`, or where this process runs.
    pub(crate) fn show(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        let viewport = self.current_viewport(viewport)?;
        let backend = self.host_of(&location.server)?;
        backend.open(viewport.as_deref(), location)?;
        if viewport.is_none()
            && let Some(command) = backend.attach_command(location)?
        {
            // A plain terminal becomes the host's own client.
            let status = std::process::Command::new(&command[0])
                .args(&command[1..])
                .env_remove("TMUX")
                .status()?;
            ensure!(status.success(), "Terminal attachment failed");
        }
        Ok(())
    }

    pub(crate) fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()> {
        self.host_of_viewport(viewport)?
            .popup(viewport, title, command)
    }

    /// The viewports of every host, each host's most recently used first.
    pub(crate) fn viewports(&self) -> Vec<Viewport> {
        self.backends
            .iter()
            .filter_map(|backend| backend.viewports().ok())
            .flatten()
            .collect()
    }

    /// The viewport this process runs in, given an explicit one or found from
    /// its environment.
    pub(crate) fn current_viewport(&self, viewport: Option<&str>) -> Result<Option<String>> {
        if let Some(viewport) = viewport {
            return Ok(Some(viewport.to_owned()));
        }
        for backend in &self.backends {
            if let Some(found) = backend.current_viewport(None, std::process::id())? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Pane IDs the owner focused, newest first, across hosts.
    pub(crate) fn recent_panes(&self) -> Vec<String> {
        self.backends
            .iter()
            .filter_map(|backend| backend.recent_panes().ok())
            .flatten()
            .collect()
    }

    /// The host's own chooser in `viewport`.
    pub(crate) fn native_chooser(&self, viewport: Option<&str>) -> Result<()> {
        match viewport {
            Some(viewport) => self
                .host_of_viewport(viewport)?
                .native_chooser(Some(viewport)),
            None => self.default_host()?.native_chooser(None),
        }
    }

    /// The pane this process runs in, whichever host holds it.
    pub(crate) fn current_pane(&self) -> Option<(String, String)> {
        self.backends.iter().find_map(|backend| {
            let pane = backend.current_pane(std::process::id()).ok()??;
            Some((backend.kind(), pane))
        })
    }

    /// Whether a viewport's host lets graphics through to its terminal.
    pub(crate) fn graphics_pass(&self, viewport: Option<&str>) -> Result<bool> {
        match viewport {
            Some(viewport) => self.host_of(viewport)?.graphics_pass(),
            None => self.default_host()?.graphics_pass(),
        }
    }

    /// The session named `project` in the host of `server`, or the default
    /// host when it has none yet.
    pub(crate) fn find_project(
        &self,
        project: &str,
        server: &str,
    ) -> Result<(&Arc<dyn Backend>, Option<String>)> {
        let backend = if server.is_empty() {
            self.default_host()?
        } else {
            self.host_of(server)?
        };
        let (_, sessions) = backend.sessions()?;
        let id = sessions
            .into_iter()
            .find(|session| session.name == project)
            .map(|session| session.id);
        Ok((backend, id))
    }

    /// Whether a session named `name` already exists in the default host.
    pub(crate) fn session_named(&self, name: &str) -> bool {
        self.default_host()
            .and_then(|backend| backend.sessions())
            .is_ok_and(|(_, sessions)| sessions.iter().any(|session| session.name == name))
    }

    pub(crate) fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        self.default_host()?.create_session(name, cwd)
    }
}

pub(crate) trait Host: Send + Sync {
    /// The host's own address. It scopes the Master, Personal Hub, and the
    /// launches the scheduler makes into this host.
    fn socket(&self) -> &Path;

    /// The current host lifetime; placed agents carry it as their server.
    fn server_key(&self) -> Result<String>;

    /// Every pane, without agents placed into them yet.
    fn panes(&self) -> Result<Vec<Pane>>;

    /// Project sessions, with the host lifetime they were read in.
    fn sessions(&self) -> Result<(String, Vec<Session>)>;

    /// The last `lines` lines of a pane's screen and scrollback.
    fn capture(&self, pane: &Pane, lines: u32) -> Result<String>;

    /// A pane's visible screen with its text attributes.
    fn screen(&self, pane: &Pane) -> Result<Screen>;

    /// An opaque record of the clients currently showing the pane and their
    /// last input; empty when none does.
    fn pane_viewers(&self, pane: &Pane) -> Result<String>;

    /// An opaque revision that changes whenever someone types into the pane.
    fn input_revision(&self, server: &str, pane: &str) -> Result<String>;

    /// An opaque fingerprint of every pane's input revision.
    fn input_revisions(&self) -> String;

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>>;

    /// The project a launch destination names, checked against the live host.
    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String>;

    /// Start `command` in a fresh pane of the destination's project. The core
    /// has already checked and fenced the launch; the host only places it.
    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    /// The live process the pane at `location` was started with.
    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt>;

    /// Settle a starting Master once its agent is discovered.
    fn observe_master_start(&self, server: &str, panes: &[Pane]) {
        crate::launch::observe_master_start(self, server, panes)
    }

    fn launch_agent(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::agent(self, provider, cwd, destination, arguments)
    }

    fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::profile(self, provider, cwd, destination, profile, arguments)
    }

    /// Start an agent for a schedule, resuming `session_id` when given.
    fn schedule_launch(
        &self,
        provider: Provider,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        crate::launch::scheduled(self, provider, cwd, session, arguments, session_id)
    }

    fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::command(self, cwd, destination, command)
    }

    fn launch_master_command(
        &self,
        guard: &Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::master_command(self, guard, project, cwd, destination, command)
    }

    /// Reopen an exited conversation from history.
    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt> {
        crate::launch::restore(self, entry)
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
        crate::launch::validate_idle_restore(entry, pane_pid, pane_start, persist)
    }
}

impl Host for Hosts {
    fn socket(&self) -> &Path {
        &self.socket
    }

    fn server_key(&self) -> Result<String> {
        self.default_host()?.server_key()
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        let mut panes = Vec::new();
        for backend in &self.backends {
            panes.extend(backend.panes()?.into_iter().map(muxscope_host::Pane::empty));
        }
        Ok(panes)
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        self.default_host()?.sessions()
    }

    fn capture(&self, pane: &Pane, lines: u32) -> Result<String> {
        self.host_of(&pane.server)?.capture(&pane.location(), lines)
    }

    fn screen(&self, pane: &Pane) -> Result<Screen> {
        self.screen_at(&pane.location())
    }

    fn pane_viewers(&self, pane: &Pane) -> Result<String> {
        self.host_of(&pane.server)?.pane_viewers(&pane.location())
    }

    fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        self.host_of(server)?.input_revision(server, pane)
    }

    fn input_revisions(&self) -> String {
        self.backends
            .iter()
            .map(|backend| backend.input_revisions())
            .collect()
    }

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>> {
        Ok(Box::new(PinnedPane {
            hosts: self.clone(),
            pin: pinned(pane)?,
        }))
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        self.destination_host(destination)?
            .launch_project(destination)
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        self.destination_host(&destination)?
            .place(cwd, destination, command)
    }

    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt> {
        let root = self.host_of(&location.server)?.root(location)?;
        Ok(Receipt {
            target: root.target,
            server: root.server,
            pane_pid: root.pane_pid,
            pane_start: root.pane_start,
        })
    }
}

impl Hosts {
    fn destination_host(&self, destination: &LaunchDestination<'_>) -> Result<&Arc<dyn Backend>> {
        match destination {
            LaunchDestination::Existing { server, .. } => self.host_of(server),
            LaunchDestination::New { .. } => self.default_host(),
        }
    }
}

/// Typed input pinned to one pane's exact process.
struct PinnedPane {
    hosts: Hosts,
    pin: Pin,
}

impl Input for PinnedPane {
    fn submit(&self, text: &str) -> Result<()> {
        self.hosts
            .type_into(&self.pin, &Typed::Submit(text.to_owned()))
    }

    fn key(&self, key: KeyEvent) -> Result<()> {
        if let Some(key) = KeyPress::from_event(key) {
            self.hosts.type_into(&self.pin, &Typed::Key(key))?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn panes() -> Vec<Pane> {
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
                cwd: "/tmp/project".into(),
                dead: false,
                agents: vec![],
            })
            .collect()
    }

    pub(crate) fn master_pane() -> Pane {
        muxscope_tmux::parse_pane::<Agent>(
            &[
                "$1",
                "configured-master",
                "0",
                "0",
                "@1",
                "0",
                "Master",
                "1",
                "%1",
                "0",
                "1",
                "100",
                "fish",
                "/tmp",
                "0",
                "Master",
            ]
            .join("\x1f"),
        )
        .unwrap()
    }
}
