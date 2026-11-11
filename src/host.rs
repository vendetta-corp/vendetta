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
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Bring the desktop window of a pane forward where its host cannot; on
/// Wayland a terminal may not raise itself. Best effort: focus moved inside it.
/// A process and its ancestors, as far as `descendant` would look.
fn ancestry(mut pid: u32) -> std::collections::HashSet<u32> {
    let mut chain = std::collections::HashSet::new();
    for _ in 0..64 {
        chain.insert(pid);
        let Some(parent) = muxscope_protocol::process::info(pid)
            .map(|(parent, _)| parent)
            .filter(|parent| *parent > 0 && *parent != pid)
        else {
            break;
        };
        pid = parent;
    }
    chain
}

fn raise(backend: &dyn Backend, location: &TerminalRef) {
    if backend.persistent() || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let pid = backend
        .panes()
        .ok()
        .into_iter()
        .flatten()
        .find(|pane| Some(pane.id.as_str()) == location.pane())
        .map(|pane| pane.pid);
    if let Some(pid) = pid {
        let _ = crate::ui::focus_desktop(pid);
    }
}

/// Whether a terminal process serves a connection from another machine.
fn remote_terminal(pid: u32) -> bool {
    muxscope_protocol::process::environment(pid).is_some_and(|environment| {
        environment
            .split(|byte| *byte == 0)
            .any(|entry| entry.starts_with(b"SSH_CONNECTION=") || entry.starts_with(b"SSH_TTY="))
    })
}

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

/// The tmux socket Muxscope names: the one given, else the server this process
/// runs in, else tmux's default, which need not be running.
pub(crate) fn resolve_socket(socket: Option<PathBuf>) -> Result<PathBuf> {
    let socket = socket
        .or_else(|| {
            let tmux = std::env::var("TMUX").ok()?;
            let socket = tmux.rsplitn(3, ',').nth(2)?;
            (!socket.is_empty()).then(|| PathBuf::from(socket))
        })
        .unwrap_or_else(muxscope_protocol::default_tmux_socket);
    muxscope_host::canonical_socket(&socket)
}

/// The hosts of `socket`, or of the tmux server this process runs in.
pub(crate) fn open(socket: Option<PathBuf>) -> Result<Arc<Hosts>> {
    Ok(Arc::new(Hosts::new(resolve_socket(socket)?)))
}

/// Unit tests reach tmux in this process, never the hosts the owner runs.
#[cfg(test)]
fn local_tmux(socket: &Path) -> Option<Arc<dyn Backend>> {
    Some(Arc::new(muxscope_tmux::Tmux {
        socket: socket.to_owned(),
    }))
}

#[cfg(not(test))]
fn local_tmux(_: &Path) -> Option<Arc<dyn Backend>> {
    None
}

/// Whether a tmux host serves the server at `socket`. A process names one tmux
/// server and never acts on another; a host that cannot say serves none.
fn serves(remote: &muxscope_host::rpc::Remote, socket: &Path) -> bool {
    let Ok(key) = remote.server_key() else {
        return false;
    };
    let address = muxscope_host::server_parts(&key).map_or(key.as_str(), |(address, ..)| address);
    let canonical = |path: &Path| muxscope_host::canonical_socket(path).ok();
    canonical(Path::new(address)).is_some_and(|served| Some(served) == canonical(socket))
}

/// The hosts of an already resolved `socket`.
pub(crate) fn at(socket: &Path) -> Arc<Hosts> {
    Arc::new(Hosts::new(socket.to_owned()))
}

/// Every host of this user. `socket` scopes the Master, Personal Hub, and the
/// launches the scheduler makes. Hosts are plugins the worker runs, found by
/// their sockets, rechecked at most once a second.
#[derive(Clone)]
pub(crate) struct Hosts {
    socket: PathBuf,
    inventory: Arc<Mutex<Inventory>>,
    /// Where a launch with no place to follow goes, if not `[launch] host`.
    preferred: Option<String>,
}

#[derive(Default)]
struct Inventory {
    checked: Option<Instant>,
    remotes: Vec<Arc<dyn Backend>>,
    /// Each host's last panes, so a host restarting reads as unavailable,
    /// not as its agents having moved or ended.
    panes: HashMap<String, (Instant, Vec<muxscope_host::Pane>)>,
}

/// How often the host sockets are rechecked.
const DISCOVERY: Duration = Duration::from_secs(1);
/// How long a host's panes outlast the host before they count as gone.
const PANES_OUTLIVE: Duration = Duration::from_secs(30);

impl Hosts {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            inventory: Arc::default(),
            preferred: None,
        }
    }

    /// These hosts, sending launches with no place to follow to `kind`.
    pub(crate) fn preferring(&self, kind: Option<String>) -> Self {
        Self {
            preferred: kind.or_else(|| self.preferred.clone()),
            ..self.clone()
        }
    }

    /// Every running host.
    pub(crate) fn backends(&self) -> Vec<Arc<dyn Backend>> {
        let mut inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inventory.checked.is_none_or(|at| at.elapsed() >= DISCOVERY) {
            // A unit test must never reach the hosts the owner is running.
            inventory.remotes = (!cfg!(test))
                .then(muxscope_host::rpc::Remote::discover)
                .unwrap_or_default()
                .into_iter()
                .filter(|remote| {
                    remote.kind() != muxscope_host::TMUX || serves(remote, &self.socket)
                })
                .map(|remote| Arc::new(remote) as Arc<dyn Backend>)
                .collect();
            inventory.checked = Some(Instant::now());
        }
        let mut backends: Vec<Arc<dyn Backend>> = local_tmux(&self.socket).into_iter().collect();
        backends.extend(inventory.remotes.iter().cloned());
        backends
    }

    /// Where a launch goes without a place to follow: `[launch] host`, else tmux.
    pub(crate) fn default_host(&self) -> Result<Arc<dyn Backend>> {
        let kind = match &self.preferred {
            Some(kind) => kind.as_str(),
            None => crate::terminal::default_host(),
        };
        let found = self
            .backends()
            .into_iter()
            .find(|backend| backend.kind() == kind);
        found.with_context(|| format!("The {kind} host is not running"))
    }

    /// The host of a server identity; identities of no running host are refused.
    pub(crate) fn host_of(&self, server: &str) -> Result<Arc<dyn Backend>> {
        let kind = muxscope_host::server_kind(server).context("This has no terminal to act on")?;
        self.backends()
            .into_iter()
            .find(|backend| backend.kind() == kind)
            .with_context(|| format!("The {kind} host is not running"))
    }

    /// The sessions of the host of `server`.
    pub(crate) fn sessions_of(&self, server: &str) -> Result<Vec<Session>> {
        Ok(self.host_of(server)?.sessions()?.1)
    }

    /// Size the pane at `location` for a preview of `width`×`height`, where its
    /// host may (see [`muxscope_host::Backend::fit`]).
    pub(crate) fn fit(&self, location: &TerminalRef, width: u16, height: u16) -> Result<()> {
        self.host_of(&location.server)?.fit(location, width, height)
    }

    pub(crate) fn screen_at(&self, location: &TerminalRef) -> Result<Screen> {
        // A chooser previewing its own pane would mirror itself.
        let own = muxscope_protocol::process::descriptor(std::process::id(), 0)
            .map(|path| path.to_string_lossy().into_owned());
        self.host_of(&location.server)?
            .screen(location, own.as_deref())
    }

    /// Where process `pid` is shown, for its hook's record; a process in no
    /// terminal host asks nothing of them.
    pub(crate) fn placement(&self, pid: u32, start: &str) -> Option<muxscope_host::Placement> {
        self.backends()
            .iter()
            .find_map(|backend| backend.placement(pid, start).ok().flatten())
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

    /// Show `location` in `viewport`, or where this process runs. A viewport of
    /// another host shows it through whichever of the pane's host's viewports
    /// runs inside it, else one reachable beside it, else a new attachment.
    pub(crate) fn show(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        let viewport = self.current_viewport(viewport)?;
        let backend = self.host_of(&location.server)?;
        let Some(viewport) = viewport else {
            backend.open(None, location)?;
            raise(&*backend, location);
            if let Some(command) = backend.attach_command(location)? {
                // A plain terminal becomes the host's own client.
                let status = std::process::Command::new(&command[0])
                    .args(&command[1..])
                    .env_remove("TMUX")
                    .status()?;
                ensure!(status.success(), "Terminal attachment failed");
            }
            return Ok(());
        };
        let front = self.host_of(&viewport)?;
        if front.kind() == backend.kind() {
            return backend.open(Some(&viewport), location);
        }
        let outer = front
            .viewports()?
            .into_iter()
            .find(|candidate| candidate.id == viewport)
            .context("Originating terminal disappeared")?;
        let behind = backend.viewports()?;
        // The pane's host shows through this very terminal.
        if let Some(inner) = behind
            .iter()
            .find(|inner| muxscope_ui_common::desktop::descendant(inner.pid, outer.pid))
        {
            return backend.open(Some(&inner.id), location);
        }
        // This terminal shows through the pane's host, as tmux inside Kitty does.
        if behind
            .iter()
            .any(|around| muxscope_ui_common::desktop::descendant(outer.pid, around.pid))
        {
            backend.open(None, location)?;
            raise(&*backend, location);
            return Ok(());
        }
        // A terminal over SSH cannot bring a window of the desktop forward.
        if remote_terminal(outer.pid) && !backend.persistent() {
            anyhow::bail!(
                "This agent runs in {} on the desktop; preview it and type into it from here",
                backend.kind()
            );
        }
        if backend.attach_command(location)?.is_none() {
            backend.open(None, location)?;
            raise(&*backend, location);
            return Ok(());
        }
        // A viewport of the pane's host beside this one, in the same host.
        let windows = front.viewports()?;
        for inner in &behind {
            if let Some(window) = windows
                .iter()
                .find(|window| muxscope_ui_common::desktop::descendant(inner.pid, window.pid))
            {
                backend.open(Some(&inner.id), location)?;
                let server = front
                    .panes()?
                    .into_iter()
                    .find(|pane| pane.id == window.pane)
                    .context("Originating terminal disappeared")?
                    .location();
                return front.open(Some(&window.id), &server);
            }
        }
        if let Some(inner) = behind.first() {
            // Shown by a terminal this host cannot reach, such as another desktop's.
            return backend.open(Some(&inner.id), location);
        }
        let command = backend
            .attach_command(location)?
            .context("This host cannot be shown elsewhere")?;
        let parts: Vec<&str> = command.iter().map(String::as_str).collect();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let receipt = front.place(
            &home,
            LaunchDestination::New {
                name: &outer.session_name,
            },
            &parts,
        )?;
        front.open(Some(&viewport), &receipt.location())
    }

    /// What a viewport shows, through any host running inside it.
    pub(crate) fn innermost(&self, viewport: &str) -> Option<Viewport> {
        let viewports = self.viewports();
        let outer = viewports
            .iter()
            .find(|candidate| candidate.id == viewport)?;
        let inner = viewports.iter().find(|candidate| {
            muxscope_host::server_kind(&candidate.id) != muxscope_host::server_kind(&outer.id)
                && muxscope_ui_common::desktop::descendant(candidate.pid, outer.pid)
        });
        Some(inner.unwrap_or(outer).clone())
    }

    /// The kind of host a viewport's innermost pane belongs to.
    pub(crate) fn innermost_kind(&self, viewport: &str) -> Option<String> {
        let shown = self.innermost(viewport)?;
        muxscope_host::server_kind(&shown.id).map(str::to_owned)
    }

    /// A pane of the Agents of the project a viewport shows, for the key that
    /// opens them.
    pub(crate) fn agents_pane(&self, viewport: &str) -> Result<TerminalRef> {
        let shown = self
            .innermost(viewport)
            .context("Originating terminal disappeared")?;
        let panes = self.panes()?;
        let project = panes
            .iter()
            .find(|pane| pane.id == shown.pane)
            .map(|pane| pane.session_name.clone())
            .context("This terminal shows no project")?;
        panes
            .iter()
            .filter(|pane| pane.session_name == project && pane.managed_project.is_some())
            .max_by_key(|pane| (pane.window_active && pane.active, pane.activity))
            .map(Pane::location)
            .with_context(|| format!("{project} has no Agents yet"))
    }

    pub(crate) fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()> {
        self.host_of(viewport)?.popup(viewport, title, command)
    }

    /// The viewports of every host, each host's most recently used first.
    pub(crate) fn viewports(&self) -> Vec<Viewport> {
        self.backends()
            .iter()
            .filter_map(|backend| backend.viewports().ok())
            .flatten()
            .collect()
    }

    /// A desktop-wide key in desktop window `window`, taken by the host whose
    /// window it is; false when none's.
    pub(crate) fn shortcut(
        &self,
        window: u32,
        key: &str,
        action: &str,
        program: &[String],
    ) -> Result<bool> {
        for backend in self.backends() {
            if backend.shortcut(window, key, action, program)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The outermost viewport inside desktop window `window`: its terminal's,
    /// before a multiplexer's client running in that terminal.
    pub(crate) fn viewport_in(&self, window: u32) -> Option<String> {
        // Steps from a viewport's process up to the window's.
        let depth = |mut pid: u32| {
            let mut steps = 0;
            while pid != window && pid > 1 && steps < 64 {
                pid = muxscope_ui_common::process::info(pid).map_or(0, |(parent, _)| parent);
                steps += 1;
            }
            steps
        };
        self.viewports()
            .into_iter()
            .filter(|viewport| muxscope_ui_common::desktop::descendant(viewport.pid, window))
            .min_by_key(|viewport| depth(viewport.pid))
            .map(|viewport| viewport.id)
    }

    /// Float `command` over the focused desktop window, through a host that can.
    pub(crate) fn float(&self, command: &[String]) -> Result<()> {
        for backend in self.backends() {
            if backend.float(command)? {
                return Ok(());
            }
        }
        anyhow::bail!("Nothing here can float the chooser over the desktop; Kitty's host can")
    }

    /// The viewport this process runs in, given an explicit one or found from
    /// its environment.
    pub(crate) fn current_viewport(&self, viewport: Option<&str>) -> Result<Option<String>> {
        if let Some(viewport) = viewport {
            return Ok(Some(viewport.to_owned()));
        }
        for backend in self.backends() {
            if let Some(found) = backend.current_viewport(None, std::process::id())? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Pane IDs the owner focused, newest first within each host, with the
    /// `first` kind's ahead of the others.
    pub(crate) fn recent_panes(&self, first: Option<&str>) -> Vec<String> {
        let mut backends = self.backends();
        backends.sort_by_key(|backend| Some(backend.kind().as_str()) != first);
        backends
            .iter()
            .filter_map(|backend| backend.recent_panes().ok())
            .flatten()
            .collect()
    }

    /// The host's own chooser in `viewport`.
    pub(crate) fn native_chooser(&self, viewport: Option<&str>) -> Result<()> {
        match viewport {
            Some(viewport) => self.host_of(viewport)?.native_chooser(Some(viewport)),
            None => self.default_host()?.native_chooser(None),
        }
    }

    /// The pane this process runs in, whichever host holds it.
    pub(crate) fn current_pane(&self) -> Option<(String, String)> {
        self.backends().iter().find_map(|backend| {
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
    ) -> Result<(Arc<dyn Backend>, Option<String>)> {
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
        crate::person::refuse_host("a terminal session")?;
        crate::machines::refuse_clone(cwd)?;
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
        choice: &crate::harnesses::Choice,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::agent(self, provider, cwd, destination, choice, arguments)
    }

    fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        choice: &crate::harnesses::Choice,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::profile(self, provider, cwd, destination, profile, choice, arguments)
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
        match self.default_host() {
            Ok(host) => host.server_key(),
            // No host to launch into is no reason to stop listing agents.
            Err(_) => Ok(self.socket.to_string_lossy().into_owned()),
        }
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        let backends = self.backends();
        let mut panes = Vec::new();
        let mut viewports = Vec::new();
        for backend in &backends {
            let kind = backend.kind();
            let found = match backend.panes() {
                Ok(found) => {
                    self.remember_panes(&kind, &found);
                    found
                }
                Err(_) => self.last_panes(&kind),
            };
            if backends.len() > 1 {
                viewports.extend(
                    backend
                        .viewports()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|viewport| (kind.clone(), viewport.pid)),
                );
            }
            panes.extend(found.into_iter().map(|pane| (kind.clone(), pane)));
        }
        // A host gone from the sockets still shows until it has been gone a while.
        for (kind, found) in self.gone_hosts(&backends) {
            panes.extend(found.into_iter().map(|pane| (kind.clone(), pane)));
        }
        // A window whose foreground is another host's client is that client,
        // already listed through that host; its shell is nothing to choose.
        // Each viewport's ancestry is read once, not once per pane.
        let ancestries: Vec<(String, std::collections::HashSet<u32>)> = viewports
            .into_iter()
            .map(|(viewer, pid)| (viewer, ancestry(pid)))
            .collect();
        Ok(panes
            .into_iter()
            .filter(|(kind, pane)| {
                pane.pid == 0
                    || !ancestries
                        .iter()
                        .any(|(viewer, chain)| viewer != kind && chain.contains(&pane.pid))
            })
            .map(|(_, pane)| pane.empty())
            .collect())
    }

    /// Every host's sessions, with the default host's lifetime; an unreachable
    /// host has none to offer. Each session names its own lifetime.
    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        let server = self.server_key()?;
        let default = self.default_host().ok();
        let kind = default.as_ref().map(|host| host.kind());
        let mut sessions = match default {
            Some(host) => host.sessions()?.1,
            None => Vec::new(),
        };
        for backend in self.backends() {
            if Some(backend.kind()) != kind
                && let Ok((_, found)) = backend.sessions()
            {
                sessions.extend(found);
            }
        }
        Ok((server, sessions))
    }

    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt> {
        // Back in the kind of host it ran in, wherever new launches go now.
        let kind = muxscope_host::server_kind(&entry.server).map(str::to_owned);
        crate::launch::restore(&self.preferring(kind), entry)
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
        self.backends()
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
        crate::person::refuse_host("a launch")?;
        crate::machines::refuse_clone(cwd)?;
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
    fn remember_panes(&self, kind: &str, panes: &[muxscope_host::Pane]) {
        let mut inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inventory
            .panes
            .insert(kind.to_owned(), (Instant::now(), panes.to_vec()));
    }

    fn last_panes(&self, kind: &str) -> Vec<muxscope_host::Pane> {
        let inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inventory
            .panes
            .get(kind)
            .filter(|(at, _)| at.elapsed() < PANES_OUTLIVE)
            .map(|(_, panes)| panes.clone())
            .unwrap_or_default()
    }

    fn gone_hosts(&self, running: &[Arc<dyn Backend>]) -> Vec<(String, Vec<muxscope_host::Pane>)> {
        let inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inventory
            .panes
            .iter()
            .filter(|(kind, (at, _))| {
                at.elapsed() < PANES_OUTLIVE
                    && !running.iter().any(|backend| backend.kind() == **kind)
            })
            .map(|(kind, (_, panes))| (kind.clone(), panes.clone()))
            .collect()
    }

    fn destination_host(&self, destination: &LaunchDestination<'_>) -> Result<Arc<dyn Backend>> {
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

    #[test]
    fn an_ancestry_holds_what_descendant_finds() {
        let me = std::process::id();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let chain = ancestry(child.id());
        for pid in [child.id(), me, std::os::unix::process::parent_id()] {
            assert!(chain.contains(&pid), "{pid} missing from {chain:?}");
            assert!(muxscope_ui_common::desktop::descendant(child.id(), pid));
        }
        assert!(!ancestry(me).contains(&child.id()));
        assert!(!muxscope_ui_common::desktop::descendant(me, child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }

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
                "0",
                "Master",
                "/tmp",
            ]
            .join("\t"),
        )
        .unwrap()
    }
}
