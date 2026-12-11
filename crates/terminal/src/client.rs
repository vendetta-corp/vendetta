//! Every terminal of this user, as a process reaches them over their sockets
//! (docs/terminals.md): found and rechecked once a second, each behind
//! [`Backend`], routed by the kind in a server identity, and showing a pane
//! through whichever viewport can. The worker builds its launch rules on
//! top; the TUI uses it as it is.
use crate::{
    Backend, Input as Typed, LaunchDestination, Pane, Pin, Scope, Screen, Session, TerminalRef,
    Viewport,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// A process and its ancestors, as far as `descendant` would look.
fn ancestry(mut pid: u32) -> std::collections::HashSet<u32> {
    let mut chain = std::collections::HashSet::new();
    for _ in 0..64 {
        chain.insert(pid);
        let Some(parent) = vendetta_protocol::process::info(pid)
            .map(|(parent, _)| parent)
            .filter(|parent| *parent > 0 && *parent != pid)
        else {
            break;
        };
        pid = parent;
    }
    chain
}

/// Whether a terminal process serves a connection from another host.
fn remote_terminal(pid: u32) -> bool {
    vendetta_protocol::process::environment(pid).is_some_and(|environment| {
        environment
            .split(|byte| *byte == 0)
            .any(|entry| entry.starts_with(b"SSH_CONNECTION=") || entry.starts_with(b"SSH_TTY="))
    })
}

/// Pin `pane` to the process it runs now.
pub fn pinned<A>(pane: &Pane<A>) -> Result<Pin> {
    let start = vendetta_protocol::process::process_start(pane.pid);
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

/// The tmux socket Vendetta names: the one given, else the server this process
/// runs in, else tmux's default, which need not be running.
pub fn resolve_socket(socket: Option<PathBuf>) -> Result<PathBuf> {
    let socket = socket
        .or_else(|| {
            let tmux = vendetta_instance::var("TMUX").ok()?;
            let socket = tmux.rsplitn(3, ',').nth(2)?;
            (!socket.is_empty()).then(|| PathBuf::from(socket))
        })
        .unwrap_or_else(vendetta_protocol::default_tmux_socket);
    crate::canonical_socket(&socket)
}

/// Whether a tmux terminal serves the server at `socket`. A process names one tmux
/// server and never acts on another; a terminal that cannot say serves none.
fn serves(remote: &crate::rpc::Remote, socket: &Path) -> bool {
    let Ok(key) = remote.server_key() else {
        return false;
    };
    let address = crate::server_parts(&key).map_or(key.as_str(), |(address, ..)| address);
    let canonical = |path: &Path| crate::canonical_socket(path).ok();
    canonical(Path::new(address)).is_some_and(|served| Some(served) == canonical(socket))
}

/// `find`'s answer, tried again every [`STARTING_POLL`] for up to `window`
/// while it fails and what it looks for is `expected`.
fn while_starting<T>(
    expected: bool,
    window: Duration,
    mut find: impl FnMut() -> Result<T>,
) -> Result<T> {
    let deadline = Instant::now() + window;
    loop {
        let found = find();
        if found.is_ok() || !expected || Instant::now() >= deadline {
            return found;
        }
        std::thread::sleep(STARTING_POLL);
    }
}

/// Every terminal of this user. `socket` scopes the Master, Personal Hub, and the
/// launches the scheduler makes. Terminals are plugins the worker runs, found by
/// their sockets, rechecked at most once a second.
#[derive(Clone)]
pub struct Terminals {
    socket: PathBuf,
    inventory: Arc<Mutex<Inventory>>,
    /// Where a launch with no place to follow goes, if not `[launch] terminal`.
    preferred: Option<String>,
    settings: Arc<Settings>,
}

/// What the process holding the terminals decides for them.
pub struct Settings {
    /// The kind a launch with no place to follow goes to: `[launch] terminal`.
    pub default_kind: Box<dyn Fn() -> String + Send + Sync>,
    /// Brings forward the desktop window that holds a process, where a terminal
    /// cannot raise itself.
    pub raise: Box<dyn Fn(u32) + Send + Sync>,
    /// Whether to find the terminals that run; unit tests never reach the owner's.
    pub discover: bool,
    /// Whether a terminal of this kind is configured to run, so a launch waits
    /// for it while it starts.
    pub expected: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// Terminals in this process, such as a unit test's own tmux.
    pub local: Vec<Arc<dyn Backend>>,
}

#[derive(Default)]
struct Inventory {
    checked: Option<Instant>,
    remotes: Vec<Arc<dyn Backend>>,
    /// Each terminal's last panes, so a terminal restarting reads as unavailable,
    /// not as its agents having moved or ended.
    panes: HashMap<String, (Instant, Vec<crate::Pane>)>,
}

/// How often the terminal sockets are rechecked.
const DISCOVERY: Duration = Duration::from_secs(1);
/// How long a launch waits for a configured terminal that is still starting:
/// a worker just started, or its terminal plugin restarting.
const STARTING: Duration = Duration::from_secs(15);
/// How often it looks again meanwhile.
const STARTING_POLL: Duration = Duration::from_millis(200);
/// How long a terminal's panes outlast the terminal before they count as gone.
const PANES_OUTLIVE: Duration = Duration::from_secs(30);

impl Terminals {
    pub fn new(socket: PathBuf, settings: Settings) -> Self {
        Self {
            socket,
            inventory: Arc::default(),
            preferred: None,
            settings: Arc::new(settings),
        }
    }

    /// The tmux server these terminals are scoped to.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// These terminals, sending launches with no place to follow to `kind`.
    pub fn preferring(&self, kind: Option<String>) -> Self {
        Self {
            preferred: kind.or_else(|| self.preferred.clone()),
            ..self.clone()
        }
    }

    /// Every running terminal.
    pub fn backends(&self) -> Vec<Arc<dyn Backend>> {
        let mut inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inventory.checked.is_none_or(|at| at.elapsed() >= DISCOVERY) {
            // A unit test must never reach the terminals the owner is running.
            inventory.remotes = self
                .settings
                .discover
                .then(crate::rpc::Remote::discover)
                .unwrap_or_default()
                .into_iter()
                .filter(|remote| remote.kind() != crate::TMUX || serves(remote, &self.socket))
                .map(|remote| Arc::new(remote) as Arc<dyn Backend>)
                .collect();
            inventory.checked = Some(Instant::now());
        }
        let mut backends: Vec<Arc<dyn Backend>> = self.settings.local.clone();
        backends.extend(inventory.remotes.iter().cloned());
        backends
    }

    fn default_kind(&self) -> String {
        match &self.preferred {
            Some(kind) => kind.clone(),
            None => (self.settings.default_kind)(),
        }
    }

    /// Where a launch goes without a place to follow: `[launch] terminal`, else tmux.
    pub fn default_terminal(&self) -> Result<Arc<dyn Backend>> {
        let kind = self.default_kind();
        let found = self
            .backends()
            .into_iter()
            .find(|backend| backend.kind() == kind);
        found.with_context(|| format!("The {kind} terminal is not running"))
    }

    /// The default terminal for a launch: one configured but still starting
    /// is waited for, up to [`STARTING`].
    pub fn launch_terminal(&self) -> Result<Arc<dyn Backend>> {
        let expected = (self.settings.expected)(&self.default_kind());
        while_starting(expected, STARTING, || {
            let found = self.default_terminal();
            if found.is_err() {
                // Look for its socket again on the next try.
                self.inventory
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .checked = None;
            }
            found
        })
    }

    /// The terminal of a server identity; identities of no running terminal are refused.
    pub fn terminal_of(&self, server: &str) -> Result<Arc<dyn Backend>> {
        let kind = crate::server_kind(server).context("This has no terminal to act on")?;
        self.backends()
            .into_iter()
            .find(|backend| backend.kind() == kind)
            .with_context(|| format!("The {kind} terminal is not running"))
    }

    /// The sessions of the terminal of `server`.
    pub fn sessions_of(&self, server: &str) -> Result<Vec<Session>> {
        Ok(self.terminal_of(server)?.sessions()?.1)
    }

    /// Size the pane at `location` for a preview of `width`×`height`, where its
    /// terminal may (see [`crate::Backend::fit`]).
    pub fn fit(
        &self,
        viewport: Option<&str>,
        location: &TerminalRef,
        width: u16,
        height: u16,
    ) -> Result<()> {
        self.terminal_of(&location.server)?
            .fit(viewport, location, width, height)
    }

    /// Put back a tab [`Self::fit`] held for `viewport` (see [`crate::Backend::unfit`]).
    pub fn unfit(&self, location: &TerminalRef, rezoom: bool) -> Result<()> {
        self.terminal_of(&location.server)?.unfit(location, rezoom)
    }

    pub fn screen_at(&self, location: &TerminalRef) -> Result<Screen> {
        // A chooser previewing its own pane would mirror itself.
        let own = vendetta_protocol::process::descriptor(std::process::id(), 0)
            .map(|path| path.to_string_lossy().into_owned());
        self.terminal_of(&location.server)?
            .screen(location, own.as_deref())
    }

    /// Where process `pid` is shown, for its hook's record; a process in no
    /// terminal asks nothing of them.
    pub fn placement(
        &self,
        pid: u32,
        start: &str,
        terminal: &[String],
    ) -> Option<crate::Placement> {
        self.backends()
            .iter()
            .find_map(|backend| backend.placement(pid, start, terminal).ok().flatten())
    }

    pub fn type_into(&self, pin: &Pin, what: &Typed) -> Result<()> {
        self.terminal_of(&pin.location.server)?.input(pin, what)
    }

    pub fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()> {
        self.terminal_of(&location.server)?
            .rename(scope, location, name)
    }

    pub fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()> {
        self.terminal_of(&location.server)?.close(scope, location)
    }

    /// Show `location` in `viewport`, or where this process runs. A viewport of
    /// another terminal shows it through whichever of the pane's terminal's viewports
    /// runs inside it, else one reachable beside it, else a new attachment.
    pub fn show(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        let viewport = self.current_viewport(viewport)?;
        let backend = self.terminal_of(&location.server)?;
        let Some(viewport) = viewport else {
            backend.open(None, location)?;
            self.raise(&*backend, location);
            if let Some(command) = backend.attach_command(location)? {
                // A plain terminal window becomes a client of the pane's terminal.
                let status = vendetta_instance::command(&command[0])
                    .args(&command[1..])
                    .env_remove("TMUX")
                    .status()?;
                ensure!(status.success(), "Terminal attachment failed");
            }
            return Ok(());
        };
        let front = self.terminal_of(&viewport)?;
        if front.kind() == backend.kind() {
            return backend.open(Some(&viewport), location);
        }
        let outer = front
            .viewports()?
            .into_iter()
            .find(|candidate| candidate.id == viewport)
            .context("Originating terminal disappeared")?;
        let behind = backend.viewports()?;
        // The pane's terminal shows through this very window.
        if let Some(inner) = behind
            .iter()
            .find(|inner| vendetta_protocol::process::descendant(inner.pid, outer.pid))
        {
            return backend.open(Some(&inner.id), location);
        }
        // This window shows through the pane's terminal, as tmux inside Kitty does.
        if behind
            .iter()
            .any(|around| vendetta_protocol::process::descendant(outer.pid, around.pid))
        {
            backend.open(None, location)?;
            self.raise(&*backend, location);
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
            self.raise(&*backend, location);
            return Ok(());
        }
        // A viewport of the pane's terminal beside this one, in the same terminal.
        let windows = front.viewports()?;
        for inner in &behind {
            if let Some(window) = windows
                .iter()
                .find(|window| vendetta_protocol::process::descendant(inner.pid, window.pid))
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
            // Shown by a window this terminal cannot reach, such as another desktop's.
            return backend.open(Some(&inner.id), location);
        }
        let command = backend
            .attach_command(location)?
            .context("This terminal cannot be shown elsewhere")?;
        let parts: Vec<&str> = command.iter().map(String::as_str).collect();
        let home = vendetta_instance::var("HOME").unwrap_or_else(|_| "/".into());
        let receipt = front.place(
            &home,
            LaunchDestination::New {
                name: &outer.session_name,
            },
            &parts,
        )?;
        front.open(Some(&viewport), &receipt.location())
    }

    /// What a viewport shows, through any terminal running inside it.
    pub fn innermost(&self, viewport: &str) -> Option<Viewport> {
        let viewports = self.viewports();
        let outer = viewports
            .iter()
            .find(|candidate| candidate.id == viewport)?;
        let inner = viewports.iter().find(|candidate| {
            crate::server_kind(&candidate.id) != crate::server_kind(&outer.id)
                && vendetta_protocol::process::descendant(candidate.pid, outer.pid)
        });
        Some(inner.unwrap_or(outer).clone())
    }

    /// The kind of terminal a viewport's innermost pane belongs to.
    pub fn innermost_kind(&self, viewport: &str) -> Option<String> {
        let shown = self.innermost(viewport)?;
        crate::server_kind(&shown.id).map(str::to_owned)
    }

    /// A pane of the Agents of the project a viewport shows, for the key that
    /// opens them.
    pub fn agents_pane(&self, viewport: &str) -> Result<TerminalRef> {
        let shown = self
            .innermost(viewport)
            .context("Originating terminal disappeared")?;
        let panes = self.panes::<()>()?;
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

    pub fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()> {
        self.terminal_of(viewport)?.popup(viewport, title, command)
    }

    /// The viewports of every terminal, each terminal's most recently used first.
    pub fn viewports(&self) -> Vec<Viewport> {
        self.backends()
            .iter()
            .filter_map(|backend| backend.viewports().ok())
            .flatten()
            .collect()
    }

    /// A desktop-wide key in desktop window `window`, taken by the terminal whose
    /// window it is; false when none's.
    pub fn shortcut(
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
    pub fn viewport_in(&self, window: u32) -> Option<String> {
        // Steps from a viewport's process up to the window's.
        let depth = |mut pid: u32| {
            let mut steps = 0;
            while pid != window && pid > 1 && steps < 64 {
                pid = vendetta_protocol::process::info(pid).map_or(0, |(parent, _)| parent);
                steps += 1;
            }
            steps
        };
        self.viewports()
            .into_iter()
            .filter(|viewport| vendetta_protocol::process::descendant(viewport.pid, window))
            .min_by_key(|viewport| depth(viewport.pid))
            .map(|viewport| viewport.id)
    }

    /// Float `command` over the focused desktop window, through a terminal that can.
    pub fn float(&self, command: &[String]) -> Result<()> {
        for backend in self.backends() {
            if backend.float(command)? {
                return Ok(());
            }
        }
        anyhow::bail!("Nothing here can float the chooser over the desktop; Kitty can")
    }

    /// The viewport this process runs in, given an explicit one or found from
    /// its environment.
    pub fn current_viewport(&self, viewport: Option<&str>) -> Result<Option<String>> {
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

    /// Pane IDs the owner focused, newest first within each terminal, with the
    /// `first` kind's ahead of the others.
    pub fn recent_panes(&self, first: Option<&str>) -> Vec<String> {
        let mut backends = self.backends();
        backends.sort_by_key(|backend| Some(backend.kind().as_str()) != first);
        backends
            .iter()
            .filter_map(|backend| backend.recent_panes().ok())
            .flatten()
            .collect()
    }

    /// The terminal's own chooser in `viewport`.
    pub fn native_chooser(&self, viewport: Option<&str>) -> Result<()> {
        match viewport {
            Some(viewport) => self.terminal_of(viewport)?.native_chooser(Some(viewport)),
            None => self.default_terminal()?.native_chooser(None),
        }
    }

    /// The pane this process runs in, whichever terminal holds it.
    pub fn current_pane(&self) -> Option<(String, String)> {
        self.backends().iter().find_map(|backend| {
            let pane = backend.current_pane(std::process::id()).ok()??;
            Some((backend.kind(), pane))
        })
    }

    /// Whether a viewport's terminal lets graphics through to the window it runs in.
    pub fn graphics_pass(&self, viewport: Option<&str>) -> Result<bool> {
        match viewport {
            Some(viewport) => self.terminal_of(viewport)?.graphics_pass(),
            None => self.default_terminal()?.graphics_pass(),
        }
    }

    /// The session named `project` in the terminal of `server`, or the default
    /// terminal when it has none yet.
    pub fn find_project(
        &self,
        project: &str,
        server: &str,
    ) -> Result<(Arc<dyn Backend>, Option<String>)> {
        let backend = if server.is_empty() {
            self.launch_terminal()?
        } else {
            self.terminal_of(server)?
        };
        let (_, sessions) = backend.sessions()?;
        let id = sessions
            .into_iter()
            .find(|session| session.name == project)
            .map(|session| session.id);
        Ok((backend, id))
    }

    /// Whether a session named `name` already exists in the default terminal.
    pub fn session_named(&self, name: &str) -> bool {
        self.default_terminal()
            .and_then(|backend| backend.sessions())
            .is_ok_and(|(_, sessions)| sessions.iter().any(|session| session.name == name))
    }

    pub fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        self.launch_terminal()?.create_session(name, cwd)
    }

    /// Bring the desktop window of a pane forward where its terminal cannot;
    /// on Wayland a terminal may not raise itself. Best effort: focus moved
    /// inside it.
    fn raise(&self, backend: &dyn Backend, location: &TerminalRef) {
        if backend.persistent() {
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
            (self.settings.raise)(pid);
        }
    }

    /// The current terminal lifetime of the default terminal; placed agents carry
    /// it as their server.
    pub fn server_key(&self) -> Result<String> {
        match self.default_terminal() {
            Ok(terminal) => terminal.server_key(),
            // No terminal to launch into is no reason to stop listing agents.
            Err(_) => Ok(self.socket.to_string_lossy().into_owned()),
        }
    }
    /// Every pane of every terminal, without agents placed in them.
    pub fn panes<A>(&self) -> Result<Vec<Pane<A>>> {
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
        // A terminal gone from the sockets still shows until it has been gone a while.
        for (kind, found) in self.gone_hosts(&backends) {
            panes.extend(found.into_iter().map(|pane| (kind.clone(), pane)));
        }
        // A window whose foreground is another terminal's client is that client,
        // already listed through that terminal; its shell is nothing to choose.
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

    /// Every terminal's sessions, with the default terminal's lifetime; an unreachable
    /// terminal has none to offer. Each session names its own lifetime.
    pub fn sessions(&self) -> Result<(String, Vec<Session>)> {
        let server = self.server_key()?;
        let default = self.default_terminal().ok();
        let kind = default.as_ref().map(|terminal| terminal.kind());
        let mut sessions = match default {
            Some(terminal) => terminal.sessions()?.1,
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

    pub fn capture<A>(&self, pane: &Pane<A>, lines: u32) -> Result<String> {
        self.terminal_of(&pane.server)?
            .capture(&pane.location(), lines)
    }

    pub fn screen<A>(&self, pane: &Pane<A>) -> Result<Screen> {
        self.screen_at(&pane.location())
    }

    pub fn pane_viewers<A>(&self, pane: &Pane<A>) -> Result<String> {
        self.terminal_of(&pane.server)?
            .pane_viewers(&pane.location())
    }

    pub fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        self.terminal_of(server)?.input_revision(server, pane)
    }

    pub fn input_revisions(&self) -> String {
        self.backends()
            .iter()
            .map(|backend| backend.input_revisions())
            .collect()
    }

    fn remember_panes(&self, kind: &str, panes: &[crate::Pane]) {
        let mut inventory = self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inventory
            .panes
            .insert(kind.to_owned(), (Instant::now(), panes.to_vec()));
    }

    /// Drops the panes kept past [`PANES_OUTLIVE`], which no read uses again:
    /// an idle connection's copy.
    pub fn forget_old_panes(&self) {
        self.inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .panes
            .retain(|_, (at, _)| at.elapsed() < PANES_OUTLIVE);
    }

    fn last_panes(&self, kind: &str) -> Vec<crate::Pane> {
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

    fn gone_hosts(&self, running: &[Arc<dyn Backend>]) -> Vec<(String, Vec<crate::Pane>)> {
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

    pub fn destination_terminal(
        &self,
        destination: &LaunchDestination<'_>,
    ) -> Result<Arc<dyn Backend>> {
        match destination {
            LaunchDestination::Existing { server, .. } => self.terminal_of(server),
            LaunchDestination::New { .. } => self.launch_terminal(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_waits_only_for_a_terminal_that_is_configured_and_starting() {
        let tries = std::cell::Cell::new(0);
        let starts_on_third = || {
            tries.set(tries.get() + 1);
            if tries.get() < 3 {
                anyhow::bail!("The tmux terminal is not running")
            }
            Ok(tries.get())
        };
        assert_eq!(
            while_starting(true, Duration::from_secs(5), starts_on_third).unwrap(),
            3
        );
        // One not configured is refused at once.
        tries.set(0);
        assert!(while_starting(false, Duration::from_secs(5), starts_on_third).is_err());
        assert_eq!(tries.get(), 1);
        // One that never comes is refused once the window ends.
        let began = Instant::now();
        let never = || -> Result<()> { anyhow::bail!("The tmux terminal is not running") };
        let refused = while_starting(true, Duration::from_millis(500), never).unwrap_err();
        assert!(refused.to_string().contains("not running"));
        assert!((Duration::from_millis(500)..Duration::from_secs(3)).contains(&began.elapsed()));
    }

    #[test]
    fn an_ancestry_holds_what_descendant_finds() {
        let me = std::process::id();
        let mut child = vendetta_instance::command("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let chain = ancestry(child.id());
        for pid in [child.id(), me, std::os::unix::process::parent_id()] {
            assert!(chain.contains(&pid), "{pid} missing from {chain:?}");
            assert!(vendetta_protocol::process::descendant(child.id(), pid));
        }
        assert!(!ancestry(me).contains(&child.id()));
        assert!(!vendetta_protocol::process::descendant(me, child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
