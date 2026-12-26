//! Kitty as a terminal: every Kitty process of this user that listens on a socket.
use crate::{
    rc,
    tree::{self, CHOOSER_VAR, OsWindow, PROJECT_VAR},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol_rt::process::{process_start, server_identity};
use vendetta_terminal::{
    Backend, Input, KeyPress, LaunchDestination, LaunchReceipt, Pane, PaneProcess, Pin, Placement,
    Root, Scope, Screen, Session, TerminalRef, Viewport, split_target, validate_session,
};

pub const KIND: &str = "kitty";
const AGENTS_TAB: &str = "Agents";
const INSTANCES_FRESH: Duration = Duration::from_secs(2);
const START_WAIT: Duration = Duration::from_secs(5);
/// Kitty builds a listing on the thread that draws and reads keys, about 16 ms
/// each, and every process asking about agents asks for one.
const LISTING_FRESH: Duration = Duration::from_millis(500);

/// One running Kitty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Instance {
    pub socket: String,
    pub pid: u32,
}

impl Instance {
    fn server(&self) -> String {
        server_identity(&format!("{KIND}:{},{}", self.socket, self.pid))
    }

    fn read_listing(&self) -> Result<Vec<OsWindow>> {
        let data = rc::call(&self.socket, "ls", json!({}))?;
        Ok(serde_json::from_str(
            data.as_str().context("Kitty sent no listing")?,
        )?)
    }
}

/// How the chooser opens over a Kitty window: a layer panel, an overlay
/// window, or a panel where the desktop has them.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Deserialize,
    serde::Serialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Popup {
    /// A panel where the desktop has them, an overlay window elsewhere.
    #[default]
    Auto,
    /// A layer panel.
    Panel,
    /// An overlay window over the Kitty window.
    Overlay,
}

impl Popup {
    /// The style the kitten reads.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Panel => "panel",
            Self::Overlay => "overlay",
        }
    }
}

pub struct Kitty {
    /// The sockets of `[plugins.terminal-kitty] sockets`; empty finds them.
    sockets: Vec<String>,
    popup: Popup,
    kitten: PathBuf,
    instances: Mutex<(Option<Instant>, Vec<Instance>)>,
    listings: Mutex<HashMap<String, Listing>>,
    revisions: Mutex<HashMap<String, u64>>,
    next_revision: AtomicU64,
}

type Listing = (Instant, Arc<Vec<OsWindow>>);

impl Kitty {
    pub fn new(sockets: Vec<String>, popup: Popup, kitten: PathBuf) -> Self {
        Self {
            sockets,
            popup,
            kitten,
            instances: Mutex::new((None, Vec::new())),
            listings: Mutex::default(),
            revisions: Mutex::new(HashMap::new()),
            next_revision: AtomicU64::new(0),
        }
    }

    /// An instance's windows, at most `LISTING_FRESH` old.
    fn listing(&self, instance: &Instance) -> Result<Arc<Vec<OsWindow>>> {
        {
            let listings = self
                .listings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((at, listing)) = listings.get(&instance.socket)
                && at.elapsed() < LISTING_FRESH
            {
                return Ok(listing.clone());
            }
        }
        let listing = Arc::new(instance.read_listing()?);
        self.listings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(instance.socket.clone(), (Instant::now(), listing.clone()));
        Ok(listing)
    }

    /// After a change here, the next listing must show it.
    fn listing_changed(&self) {
        self.listings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    fn kitten(&self) -> Result<&str> {
        self.kitten.to_str().context("Non-UTF8 kitten path")
    }

    /// Every running Kitty this terminal serves.
    pub fn instances(&self) -> Vec<Instance> {
        let mut known = self
            .instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if known.0.is_none_or(|at| at.elapsed() >= INSTANCES_FRESH) {
            known.1 = if self.sockets.is_empty() {
                crate::discover::instances()
            } else {
                self.sockets
                    .iter()
                    .filter_map(|socket| crate::discover::at(socket))
                    .collect()
            };
            known.0 = Some(Instant::now());
        }
        known.1.clone()
    }

    /// The running Kitty whose IDs carry `pid`.
    pub fn instance_with_pid(&self, pid: u32) -> Option<Instance> {
        self.instances()
            .into_iter()
            .find(|instance| instance.pid == pid)
    }

    fn instance_of(&self, server: &str) -> Result<Instance> {
        self.instances()
            .into_iter()
            .find(|instance| instance.server() == server)
            .context("That Kitty has closed")
    }

    /// Where a launch with no place to follow goes: the most recently focused.
    fn first_instance(&self) -> Result<Instance> {
        let instances = self.instances();
        let focused = instances.iter().max_by(|left, right| {
            let last = |instance: &Instance| {
                self.listing(instance)
                    .map(|listing| {
                        listing
                            .iter()
                            .flat_map(|os| &os.tabs)
                            .flat_map(|tab| &tab.windows)
                            .map(|window| window.last_focused_at)
                            .fold(0.0, f64::max)
                    })
                    .unwrap_or(0.0)
            };
            last(left).total_cmp(&last(right))
        });
        focused
            .cloned()
            .context("No Kitty with remote control is running; see docs/terminals.md")
    }

    /// The Kitty a launch goes to, started when none runs and a display is up:
    /// a schedule or the Master has nowhere else to be.
    fn launching_instance(&self) -> Result<Instance> {
        if let Ok(instance) = self.first_instance() {
            return Ok(instance);
        }
        if !self.sockets.is_empty() {
            bail!("The configured Kitty is not running");
        }
        let started = Command::new("kitty")
            .arg("--detach")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        ensure!(
            started.is_ok_and(|status| status.success()),
            "No Kitty is running and one could not start; it needs a desktop"
        );
        let deadline = Instant::now() + START_WAIT;
        while Instant::now() < deadline {
            self.instances
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0 = None;
            if let Ok(instance) = self.first_instance() {
                return Ok(instance);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("Kitty started but offers no socket; set allow_remote_control and listen_on")
    }

    /// The Kitty IDs a pane location names, checked against its lifetime.
    fn window_of(&self, location: &TerminalRef) -> Result<(Instance, u64)> {
        let instance = self.instance_of(&location.server)?;
        let pane = location.pane().unwrap_or(&location.target);
        let window = tree::kitty_id(pane, instance.pid)?;
        Ok((instance, window))
    }

    /// What the kitten's `command` reads of `pane`'s screen, however far its
    /// owner scrolled back.
    fn live(&self, pane: &TerminalRef, command: &str) -> Result<Value> {
        let (instance, window) = self.window_of(pane)?;
        let answer = rc::call(
            &instance.socket,
            "kitten",
            json!({
                "kitten": self.kitten()?,
                "args": [command],
                "match": format!("id:{window}"),
            }),
        )?;
        kitten_answer(&answer)
    }

    fn typed(&self, pin: &Pin, kind: &str, payload: &str) -> Result<()> {
        let (instance, window) = self.window_of(&pin.location)?;
        let answer = rc::call(
            &instance.socket,
            "kitten",
            json!({
                "kitten": self.kitten()?,
                "args": ["typed", pin.pid.to_string(), pin.start, kind, payload],
                "match": format!("id:{window}"),
            }),
        )?;
        kitten_answer(&answer)?;
        let mut revisions = self
            .revisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        revisions.insert(
            pin.location.pane().unwrap_or_default().to_owned(),
            self.next_revision.fetch_add(1, Ordering::Relaxed) + 1,
        );
        Ok(())
    }

    fn launch(&self, instance: &Instance, payload: Value) -> Result<u64> {
        let data = rc::call(&instance.socket, "launch", payload);
        self.listing_changed();
        let data = data?;
        data.as_str()
            .and_then(|id| id.trim().parse().ok())
            .or_else(|| data.as_u64())
            .context("Kitty sent no window; inspect it before retrying")
    }

    /// The location and process of a window a launch just made.
    fn located(&self, instance: &Instance, window: u64) -> Result<(TerminalRef, u32)> {
        let server = instance.server();
        tree::panes(&server, instance.pid, self.listing(instance)?.as_slice())
            .into_iter()
            .find(|pane| pane.id == tree::pane_id(instance.pid, window))
            .map(|pane| (pane.location(), pane.pid))
            .context("The new window closed at once")
    }

    fn all_panes(&self) -> Vec<Pane> {
        self.instances()
            .iter()
            .flat_map(|instance| {
                let listing = self.listing(instance).unwrap_or_default();
                tree::panes(&instance.server(), instance.pid, listing.as_slice())
            })
            .collect()
    }
}

/// What the kitten said, as a result.
fn kitten_answer(data: &Value) -> Result<Value> {
    let answer: Value = serde_json::from_str(data.as_str().context("The kitten said nothing")?)?;
    if let Some(error) = answer["error"].as_str() {
        bail!("{error}");
    }
    Ok(answer)
}

/// Kitty's name for a key.
fn key_name(key: &KeyPress) -> String {
    let name = match key.key.as_str() {
        "backtab" => "shift+tab",
        "null" => "ctrl+space",
        other => other,
    };
    let mut parts = Vec::new();
    if key.ctrl {
        parts.push("ctrl");
    }
    if key.alt {
        parts.push("alt");
    }
    if key.shift && key.key != "backtab" {
        parts.push("shift");
    }
    parts.push(name);
    parts.join("+")
}

/// `kitty:SOCKET:WINDOW` as its socket and window.
fn parse_viewport(viewport: &str) -> Result<(&str, u64)> {
    let rest = viewport
        .strip_prefix("kitty:")
        .context("Not a Kitty viewport")?;
    let (socket, window) = rest.rsplit_once(':').context("Invalid Kitty viewport")?;
    Ok((socket, window.parse()?))
}

impl Backend for Kitty {
    fn kind(&self) -> String {
        KIND.into()
    }

    fn persistent(&self) -> bool {
        false
    }

    fn hosts(&self) -> Result<Vec<String>> {
        Ok(self
            .instances()
            .iter()
            .map(|instance| instance.server())
            .collect())
    }

    fn server_key(&self) -> Result<String> {
        Ok(self
            .first_instance()
            .map(|instance| instance.server())
            .unwrap_or_else(|_| format!("{KIND}:")))
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        Ok(self.all_panes())
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        let mut sessions: Vec<Session> = Vec::new();
        for pane in self.all_panes() {
            match sessions
                .iter_mut()
                .find(|session| session.id == pane.session)
            {
                Some(session) => {
                    session.activity = session.activity.max(pane.activity);
                    session.attached_clients += u32::from(pane.attached && pane.active);
                }
                None => sessions.push(Session {
                    server: pane.server.clone(),
                    id: pane.session.clone(),
                    name: pane.session_name.clone(),
                    cwd: pane.cwd.clone(),
                    attached_clients: u32::from(pane.attached && pane.active),
                    activity: pane.activity,
                }),
            }
        }
        Ok((self.server_key()?, sessions))
    }

    fn capture(&self, pane: &TerminalRef, lines: u32) -> Result<String> {
        if lines == 0 {
            return Ok(self.live(pane, "screen")?["text"]
                .as_str()
                .context("Kitty sent no text")?
                .to_owned());
        }
        let (instance, window) = self.window_of(pane)?;
        let data = rc::call(
            &instance.socket,
            "get-text",
            json!({"match": format!("id:{window}"), "extent": "all"}),
        )?;
        let text = data.as_str().context("Kitty sent no text")?;
        let keep = text.lines().count().saturating_sub(lines as usize);
        Ok(text.lines().skip(keep).collect::<Vec<_>>().join("\n"))
    }

    fn screen(&self, pane: &TerminalRef, _viewer_tty: Option<&str>) -> Result<Screen> {
        let mut screen: Screen = serde_json::from_value(self.live(pane, "drawn")?)?;
        screen.text = tree::rows(&screen.text);
        Ok(screen)
    }

    fn input_activity(&self, _server: &str, pane: &str, shown: &TerminalRef) -> Result<String> {
        let (instance, window) = self.window_of(shown)?;
        // Kitty reports no typing; focus is the most it can say someone is there.
        let viewed = self.listing(&instance)?.iter().any(|os| {
            os.is_focused
                && os.tabs.iter().any(|tab| {
                    tab.is_active
                        && tab
                            .windows
                            .iter()
                            .any(|found| found.id == window && found.is_focused)
                })
        });
        let revision = self
            .revisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(pane)
            .map(u64::to_string)
            .unwrap_or_default();
        Ok(if viewed {
            format!("{revision};focused {window}")
        } else {
            format!("{revision};")
        })
    }

    fn input_revisions(&self) -> String {
        let revisions = self
            .revisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut lines: Vec<_> = revisions
            .iter()
            .map(|(pane, revision)| format!("{pane} {revision}\n"))
            .collect();
        lines.sort();
        lines.concat()
    }

    fn input(&self, pin: &Pin, input: &Input) -> Result<()> {
        ensure!(!pin.start.is_empty(), "The preview pane has closed.");
        match input {
            Input::Key(key) => self.typed(pin, "key", &key_name(key)),
            Input::Paste(text) => self.typed(pin, "paste", text),
            Input::Submit(text) => self.typed(pin, "submit", text),
        }
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        match destination {
            LaunchDestination::New { name } => {
                ensure!(
                    !name.is_empty() && !name.chars().any(char::is_control) && !name.contains(':'),
                    "Invalid project session name"
                );
                Ok((*name).to_owned())
            }
            LaunchDestination::Existing { server, session_id } => {
                let instance = self.instance_of(server)?;
                tree::panes(server, instance.pid, self.listing(&instance)?.as_slice())
                    .into_iter()
                    .find(|pane| pane.session == *session_id)
                    .map(|pane| pane.session_name)
                    .context("Selected session disappeared; refresh session discovery")
            }
        }
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        ensure!(!command.is_empty(), "Missing agent command");
        let project = self.launch_project(&destination)?;
        let instance = match &destination {
            LaunchDestination::Existing { server, .. } => self.instance_of(server)?,
            LaunchDestination::New { .. } => self.launching_instance()?,
        };
        let listing = self.listing(&instance)?;
        // An owned window of this project marks its Agents tab, whatever a
        // tab label calls it.
        let agents_tab = listing
            .iter()
            .flat_map(|os| &os.tabs)
            .find(|tab| {
                tab.windows.iter().any(|window| {
                    window.user_vars.get(PROJECT_VAR).map(String::as_str) == Some(project.as_str())
                })
            })
            .map(|tab| tab.id);
        let (assigned, args) = kitty_command(command);
        let mut environment = passed_environment();
        environment.extend(assigned);
        let mut payload = json!({
            "args": args,
            "cwd": cwd,
            "keep_focus": true,
            "add_to_session": project,
            "var": [format!("{PROJECT_VAR}={project}")],
            "env": environment,
        });
        match agents_tab {
            Some(tab) => {
                payload["type"] = json!("window");
                payload["match"] = json!(format!("id:{tab}"));
            }
            None => {
                payload["type"] = json!("tab");
                payload["tab_title"] = json!(AGENTS_TAB);
            }
        }
        let window = self.launch(&instance, payload)?;
        let (location, pid) = self.located(&instance, window)?;
        let start = process_start(pid);
        Ok(LaunchReceipt {
            target: location.target,
            server_key: location.server,
            launch_token: None,
            process: (!start.is_empty()).then_some(PaneProcess { pid, start }),
        })
    }

    fn root(&self, location: &TerminalRef) -> Result<Root> {
        let (instance, window) = self.window_of(location)?;
        let id = tree::pane_id(instance.pid, window);
        let pane = tree::panes(
            &location.server,
            instance.pid,
            self.listing(&instance)?.as_slice(),
        )
        .into_iter()
        .find(|pane| pane.id == id)
        .context("Master launch target disappeared; startup is uncertain")?;
        let pane_start = process_start(pane.pid);
        ensure!(
            !pane_start.is_empty(),
            "Master pane process identity unavailable"
        );
        Ok(Root {
            target: location.target.clone(),
            server: location.server.clone(),
            pane_pid: pane.pid,
            pane_start,
        })
    }

    fn viewports(&self) -> Result<Vec<Viewport>> {
        let mut viewports = Vec::new();
        for instance in self.instances() {
            let listing = self.listing(&instance).unwrap_or_default();
            for os in listing.iter() {
                for tab in &os.tabs {
                    for window in &tab.windows {
                        if window.user_vars.contains_key(CHOOSER_VAR) {
                            continue;
                        }
                        let project = window.project();
                        viewports.push(Viewport {
                            id: format!("{KIND}:{}:{}", instance.socket, window.id),
                            pid: window.pid,
                            pane: tree::pane_id(instance.pid, window.id),
                            session: tree::session_id(&project),
                            session_name: project,
                            window: tree::tab_id(instance.pid, tab.id),
                            activity: window.last_focused_at as u64,
                            width: window.columns,
                            height: window.lines,
                            terminal: "xterm-kitty".into(),
                            // The window's terminal, on its process's
                            // standard input.
                            pane_tty: vendetta_protocol_rt::process::descriptor(window.pid, 0)
                                .filter(|tty| tty.starts_with("/dev/"))
                                .map(|tty| tty.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            zoomed: tab.zoomed(),
                            hidden: !tab.is_active || tab.behind(window.id),
                        });
                    }
                }
            }
        }
        viewports.sort_by_key(|viewport| std::cmp::Reverse(viewport.activity));
        Ok(viewports)
    }

    fn current_viewport(&self, viewport: Option<&str>, pid: u32) -> Result<Option<String>> {
        if let Some(viewport) = viewport {
            return Ok(Some(viewport.to_owned()));
        }
        Ok(self
            .viewports()?
            .into_iter()
            .find(|candidate| crate::discover::descendant(pid, candidate.pid))
            .map(|viewport| viewport.id))
    }

    fn current_pane(&self, pid: u32) -> Result<Option<String>> {
        Ok(self
            .viewports()?
            .into_iter()
            .find(|candidate| crate::discover::descendant(pid, candidate.pid))
            .map(|viewport| viewport.pane))
    }

    fn graphics_pass(&self) -> Result<bool> {
        Ok(true)
    }

    fn open(&self, _viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        let instance = self.instance_of(&location.server)?;
        let (_, tab, pane) = split_target(&location.target)?;
        let server = location.server.as_str();
        let panes = tree::panes(server, instance.pid, self.listing(&instance)?.as_slice());
        // A session or tab shows its active window, as tmux would.
        let found = panes
            .iter()
            .filter(|found| {
                pane.is_none_or(|pane| found.id == pane)
                    && tab.is_none_or(|tab| found.window == tab)
                    && (tab.is_some() || found.session == location.target)
            })
            .max_by_key(|found| (found.active, found.activity))
            .context("That terminal has closed")?;
        let window = tree::kitty_id(&found.id, instance.pid)?;
        if found.managed_project.is_some() {
            let tab = tree::kitty_id(&found.window, instance.pid)?;
            // A layout the owner disabled leaves the window unzoomed, not unfocused.
            let _ = rc::call(
                &instance.socket,
                "goto-layout",
                json!({"layout": "stack", "match": format!("id:{tab}")}),
            );
        }
        rc::call(
            &instance.socket,
            "focus-window",
            json!({"match": format!("id:{window}")}),
        )?;
        self.listing_changed();
        Ok(())
    }

    /// Zoomed is the stack layout; otherwise the tab goes back to the layout it
    /// had before, else the first other one it may use.
    fn zoom(&self, _viewport: Option<&str>, location: &TerminalRef, zoomed: bool) -> Result<()> {
        let instance = self.instance_of(&location.server)?;
        let (_, tab, pane) = split_target(&location.target)?;
        let (tab, pane) = tab.zip(pane).context("Name a pane to zoom")?;
        let (tab, window) = (
            tree::kitty_id(tab, instance.pid)?,
            tree::kitty_id(pane, instance.pid)?,
        );
        let tab_of = |listing: &[OsWindow]| {
            listing
                .iter()
                .flat_map(|os| &os.tabs)
                .find(|found| found.id == tab && found.windows.iter().any(|w| w.id == window))
                .map(|found| (found.zoomed(), found.other_layout().map(str::to_owned)))
        };
        let (stacked, other) =
            tab_of(self.listing(&instance)?.as_slice()).context("That terminal has closed")?;
        let matched = format!("id:{tab}");
        if zoomed && !stacked {
            rc::call(
                &instance.socket,
                "goto-layout",
                json!({"layout": tree::STACK, "match": matched}),
            )
            .context("This tab cannot use Kitty's stack layout")?;
        } else if !zoomed && stacked {
            rc::call(
                &instance.socket,
                "last-used-layout",
                json!({"match": matched}),
            )?;
            self.listing_changed();
            // A tab that never had another layout takes its first other one.
            if tab_of(self.listing(&instance)?.as_slice()).is_some_and(|(stacked, _)| stacked) {
                let other = other.context("This tab's only layout is stack")?;
                rc::call(
                    &instance.socket,
                    "goto-layout",
                    json!({"layout": other, "match": matched}),
                )?;
            }
        }
        rc::call(
            &instance.socket,
            "focus-window",
            json!({"match": format!("id:{window}")}),
        )?;
        self.listing_changed();
        Ok(())
    }

    fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        validate_session(name, cwd)?;
        let instance = self.launching_instance()?;
        let (_, sessions) = self.sessions()?;
        ensure!(
            !sessions.iter().any(|session| session.name == name),
            "A session named {name} already exists; choose another name."
        );
        let window = self.launch(
            &instance,
            json!({
                "type": "tab",
                "cwd": cwd,
                "keep_focus": true,
                "add_to_session": name,
                "tab_title": name,
            }),
        )?;
        let (location, _) = self.located(&instance, window)?;
        Ok(TerminalRef::new(location.server, tree::session_id(name)))
    }

    fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()> {
        self.listing_changed();
        let instance = self.instance_of(&location.server)?;
        let (_, tab, pane) = split_target(&location.target)?;
        match scope {
            Scope::Session => bail!("Kitty sessions keep their name"),
            Scope::Window => {
                let tab = tree::kitty_id(tab.context("Invalid tab")?, instance.pid)?;
                rc::call(
                    &instance.socket,
                    "set-tab-title",
                    json!({"title": name, "match": format!("id:{tab}")}),
                )?;
            }
            Scope::Pane => {
                let window = tree::kitty_id(pane.context("Invalid pane")?, instance.pid)?;
                rc::call(
                    &instance.socket,
                    "set-window-title",
                    json!({"title": name, "match": format!("id:{window}")}),
                )?;
            }
        }
        Ok(())
    }

    fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()> {
        self.listing_changed();
        let instance = self.instance_of(&location.server)?;
        let (session, tab, pane) = split_target(&location.target)?;
        match scope {
            Scope::Pane => {
                let window = tree::kitty_id(pane.context("Invalid pane")?, instance.pid)?;
                rc::call(
                    &instance.socket,
                    "close-window",
                    json!({"match": format!("id:{window}")}),
                )?;
            }
            Scope::Window => {
                let tab = tree::kitty_id(tab.context("Invalid tab")?, instance.pid)?;
                rc::call(
                    &instance.socket,
                    "close-tab",
                    json!({"match": format!("id:{tab}")}),
                )?;
            }
            Scope::Session => {
                // Windows of other projects in a tab it shares stay open.
                let panes = tree::panes(
                    &location.server,
                    instance.pid,
                    self.listing(&instance)?.as_slice(),
                );
                for found in panes.iter().filter(|found| found.session == session) {
                    let window = tree::kitty_id(&found.id, instance.pid)?;
                    rc::call(
                        &instance.socket,
                        "close-window",
                        json!({"match": format!("id:{window}")}),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn popup(&self, viewport: &str, _title: &str, command: &[&str]) -> Result<()> {
        let (socket, window) = parse_viewport(viewport)?;
        let mut args: Vec<String> = vec!["popup".into(), self.popup.as_str().into()];
        args.extend(command.iter().map(|part| (*part).to_owned()));
        let answer = rc::call(
            socket,
            "kitten",
            json!({
                "kitten": self.kitten()?,
                "args": args,
                "match": format!("id:{window}"),
            }),
        )?;
        kitten_answer(&answer)?;
        Ok(())
    }

    /// The key as Kitty's own mapping would have taken it, in the focused
    /// window of the Kitty that is the desktop's focused window.
    fn shortcut(&self, window: u32, key: &str, action: &str, program: &[String]) -> Result<bool> {
        let Some(instance) = self.instance_with_pid(window) else {
            return Ok(false);
        };
        let mut args: Vec<String> = vec![
            "route".into(),
            key.into(),
            action.into(),
            self.popup.as_str().into(),
        ];
        // A chooser's popup runs its finished command line; the kitten adds
        // only the viewport it opens in.
        match vendetta_terminal::keys::ChooserView::of_action(action) {
            Some(view) => args.extend(vendetta_terminal::keys::chooser_command(
                program, view, None, None,
            )),
            None => args.extend(program.iter().cloned()),
        }
        let answer = rc::call(
            &instance.socket,
            "kitten",
            json!({"kitten": self.kitten()?, "args": args, "match": "recent:0"}),
        )?;
        kitten_answer(&answer)?;
        Ok(true)
    }

    /// A panel over the focused desktop window, started by the Kitty used last:
    /// a panel needs a Kitty to start it, not one in front.
    fn float(&self, command: &[String]) -> Result<bool> {
        let Ok(instance) = self.first_instance() else {
            return Ok(false);
        };
        let mut args: Vec<String> = vec!["popup".into(), "panel".into()];
        args.extend(command.iter().cloned());
        let answer = rc::call(
            &instance.socket,
            "kitten",
            json!({"kitten": self.kitten()?, "args": args}),
        )?;
        kitten_answer(&answer)?;
        Ok(true)
    }

    fn native_chooser(&self, viewport: Option<&str>) -> Result<()> {
        let socket = match viewport {
            Some(viewport) => parse_viewport(viewport)?.0.to_owned(),
            None => self.first_instance()?.socket,
        };
        rc::call(&socket, "action", json!({"action": "select_tab"}))?;
        Ok(())
    }

    fn recent_panes(&self) -> Result<Vec<String>> {
        let mut recent: Vec<(f64, String)> = Vec::new();
        for instance in self.instances() {
            for os in self.listing(&instance).unwrap_or_default().iter() {
                for tab in &os.tabs {
                    for window in &tab.windows {
                        recent.push((
                            window.last_focused_at,
                            tree::pane_id(instance.pid, window.id),
                        ));
                    }
                }
            }
        }
        recent.sort_by(|left, right| right.0.total_cmp(&left.0));
        Ok(recent.into_iter().map(|(_, pane)| pane).collect())
    }

    fn placement(&self, pid: u32, start: &str, terminal: &[String]) -> Result<Option<Placement>> {
        use vendetta_protocol_rt::process::variable;
        // As its hook ran: its Kitty and window, which outlive it.
        let window = variable(terminal, "KITTY_PID")
            .and_then(|kitty| kitty.parse::<u32>().ok())
            .zip(variable(terminal, "KITTY_WINDOW_ID").and_then(|id| id.parse::<u64>().ok()));
        for instance in self.instances() {
            let server = instance.server();
            let listing = self.listing(&instance).unwrap_or_default();
            for pane in tree::panes(&server, instance.pid, &listing) {
                let shown = match window {
                    Some((kitty, id)) => {
                        kitty == instance.pid && pane.id == tree::pane_id(instance.pid, id)
                    }
                    None => crate::discover::descendant(pid, pane.pid),
                };
                if shown {
                    let root = pane.pid == pid && !start.is_empty() && process_start(pid) == start;
                    return Ok(Some(Placement {
                        server,
                        session: pane.session.clone(),
                        pane: pane.id.clone(),
                        project: pane.session_name.clone(),
                        tab: pane.window_name.clone(),
                        managed: root.then_some(pane.managed_project.is_some()),
                    }));
                }
            }
        }
        Ok(None)
    }

    fn attach_command(&self, _location: &TerminalRef) -> Result<Option<Vec<String>>> {
        // A Kitty window can only be shown by that Kitty.
        Ok(None)
    }
}

/// The core's command as Kitty launches it: the window's environment, and the
/// program with its arguments. The command's leading `NAME=value`s, also after
/// `env [--]`, go in that environment, so the window runs, and is titled
/// after, the harness rather than `env`. Kitty strips and expands what it is
/// given there (`env` in `kitty/options/utils.py`), so each `$` goes as `$$`,
/// its literal, and a command with an assignment Kitty would strip runs
/// through `env` as it came.
fn kitty_command(command: &[&str]) -> (Vec<String>, Vec<String>) {
    let owned =
        |parts: &[&str]| -> Vec<String> { parts.iter().map(|part| (*part).to_owned()).collect() };
    let assignment = |part: &str| {
        part.split_once('=')
            .is_some_and(|(name, _)| !name.is_empty() && !name.contains('/'))
    };
    let mut rest = command;
    if let ["env", after @ ..] = rest
        && after
            .first()
            .is_some_and(|next| *next == "--" || assignment(next))
    {
        rest = after.strip_prefix(&["--"][..]).unwrap_or(after);
    }
    let count = rest.iter().take_while(|part| assignment(part)).count();
    let (assigned, program) = rest.split_at(count);
    let stripped = assigned.iter().any(|part| {
        let (name, value) = part.split_once('=').unwrap_or_default();
        name.trim() != name || value.trim() != value
    });
    if stripped || program.is_empty() {
        let mut args = owned(command);
        if command.first().is_some_and(|first| first.contains('=')) {
            args.insert(0, "env".to_owned());
        }
        return (Vec::new(), args);
    }
    (
        assigned.iter().map(|part| kitty_env(part)).collect(),
        owned(program),
    )
}

/// `NAME=value` as Kitty's launch environment reads it back: each `$` doubled,
/// which Kitty takes as one, never as a variable.
fn kitty_env(assignment: &str) -> String {
    assignment.replace('$', "$$")
}

/// What a launched agent must inherit from this worker rather than from
/// whatever environment Kitty started with.
fn passed_environment() -> Vec<String> {
    ["XDG_STATE_HOME", "XDG_RUNTIME_DIR", "VENDETTA_CONFIG"]
        .iter()
        .filter_map(|name| Some(kitty_env(&format!("{name}={}", std::env::var(name).ok()?))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_take_the_commands_assignments_as_kitty_environment() {
        let split = |command: &[&str]| kitty_command(command);
        let strings = |parts: &[&str]| {
            parts
                .iter()
                .map(|part| (*part).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            split(&["env", "--", "VENDETTA_LOGIN=codex=own", "codex", "--x=1"]),
            (
                strings(&["VENDETTA_LOGIN=codex=own"]),
                strings(&["codex", "--x=1"])
            )
        );
        assert_eq!(
            split(&["A=1", "B=2", "codex"]),
            (strings(&["A=1", "B=2"]), strings(&["codex"]))
        );
        // The Master's: several assignments, values with `=` and `/`, some empty.
        assert_eq!(
            split(&[
                "VENDETTA_MASTER_CWD=/home/me/master",
                "VENDETTA_LOGINS=claude=own,codex=own",
                "VENDETTA_LOGIN=",
                "claude",
                "--resume",
                "x=y",
            ]),
            (
                strings(&[
                    "VENDETTA_MASTER_CWD=/home/me/master",
                    "VENDETTA_LOGINS=claude=own,codex=own",
                    "VENDETTA_LOGIN=",
                ]),
                strings(&["claude", "--resume", "x=y"])
            )
        );
        assert_eq!(
            split(&[
                "env",
                "--",
                "VENDETTA_LOGINS=",
                "VENDETTA_LOGIN=",
                "/bin/codex"
            ]),
            (
                strings(&["VENDETTA_LOGINS=", "VENDETTA_LOGIN="]),
                strings(&["/bin/codex"])
            )
        );
        assert_eq!(
            split(&["env", "A=1", "codex"]),
            (strings(&["A=1"]), strings(&["codex"]))
        );
        assert_eq!(split(&["=x", "codex"]), (vec![], strings(&["=x", "codex"])));
        assert_eq!(
            split(&["codex", "A=1"]),
            (vec![], strings(&["codex", "A=1"]))
        );
        assert_eq!(split(&["/bin/a=b"]), (vec![], strings(&["/bin/a=b"])));
        assert_eq!(
            split(&["env", "--", "codex"]),
            (vec![], strings(&["codex"]))
        );
        // `env` with an option, or alone, runs as it came.
        assert_eq!(
            split(&["env", "-u", "FOO", "prog"]),
            (vec![], strings(&["env", "-u", "FOO", "prog"]))
        );
        assert_eq!(split(&["env"]), (vec![], strings(&["env"])));
        // Kitty reads `$NAME`, `${NAME}` and `$$` in a value: each `$` goes as `$$`.
        assert_eq!(
            split(&[
                "VENDETTA_MASTER_CWD=/home/me/a$HOME",
                "FOO=${BAR}/x$$",
                "claude"
            ]),
            (
                strings(&["VENDETTA_MASTER_CWD=/home/me/a$$HOME", "FOO=$${BAR}/x$$$$"]),
                strings(&["claude"])
            )
        );
        // Kitty strips names and values: such a command runs through `env` whole.
        assert_eq!(
            split(&["A=$x", "B= x", "codex"]),
            (vec![], strings(&["env", "A=$x", "B= x", "codex"]))
        );
        assert_eq!(
            split(&["env", "--", "A=1", "B=x\t", "codex"]),
            (vec![], strings(&["env", "--", "A=1", "B=x\t", "codex"]))
        );
        assert_eq!(
            split(&[" A=1", "codex"]),
            (vec![], strings(&["env", " A=1", "codex"]))
        );
        // Only the edges: inner spaces arrive as they are.
        assert_eq!(
            split(&["A=x y", "codex"]),
            (strings(&["A=x y"]), strings(&["codex"]))
        );
    }

    #[test]
    fn kitty_env_round_trips_through_kittys_expansion() {
        // Kitty 0.51.1 `kitty/utils.py` expandvars: `$$` becomes a NUL, each
        // `$NAME` or `${NAME}` a variable, then the NUL a `$`.
        fn expand(value: &str) -> String {
            let held = value.replace("$$", "\0");
            assert!(!held.contains('$'), "a lone $ Kitty would expand: {value}");
            held.replace('\0', "$")
        }
        for value in ["/home/me/a$HOME", "${BAR}/x", "$$", "a$", "$$$", "plain"] {
            assert_eq!(expand(&kitty_env(value)), value);
        }
    }

    #[test]
    fn viewports_name_their_socket_and_window() {
        assert_eq!(
            parse_viewport("kitty:/tmp/k.sock-12:7").unwrap(),
            ("/tmp/k.sock-12", 7)
        );
        assert!(parse_viewport("/dev/pts/1").is_err());
        assert!(parse_viewport("kitty:/tmp/k.sock").is_err());
    }

    #[test]
    fn keys_use_kitty_names() {
        let press = |key: &str, ctrl, alt, shift| KeyPress {
            key: key.into(),
            ctrl,
            alt,
            shift,
        };
        assert_eq!(key_name(&press("a", true, false, false)), "ctrl+a");
        assert_eq!(key_name(&press("left", false, true, false)), "alt+left");
        assert_eq!(
            key_name(&press("page_up", false, false, true)),
            "shift+page_up"
        );
        assert_eq!(key_name(&press("backtab", false, false, true)), "shift+tab");
    }
}
