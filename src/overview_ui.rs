//! The overview: every live agent's terminal on the worker's canvas, with
//! what needs the owner, what comes up, and what recently ended in a panel
//! beside it, or alone on a compact terminal. Both are reread when agents,
//! history, tasks, or the canvas change; the app and web client render the
//! same snapshots.
use crate::host::TerminalRef;
use crate::{
    canvas_ui::{self, Board, Canvas, Gesture, Move, Spot},
    codex::State,
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    icons::{Icon, IconSet},
    keys::{Action, Keys},
    preview::Preview,
};
use chrono::{DateTime, Datelike, Local, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use muxscope_protocol::Provider;
use muxscope_ui_common::team;
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// The side panel shows by default from this terminal width.
const PANEL_FROM: u16 = 160;

/// The chooser's remembered choice to show every recently ended agent on
/// the board.
const ENDED: &str = "canvas_exited";

/// What an entry opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// A live agent, by its pane when it has one, or an ended conversation.
    Agent {
        pid: u32,
        provider: String,
        pane: String,
        exited: bool,
    },
    /// An ended conversation on the board, by its conversation key.
    Ended(String),
    Schedule(String),
    Task(String),
    /// A project's `muxscope.toml` that needs the owner, by folder.
    ProjectFile(String),
}

pub(crate) enum Outcome {
    Stay,
    Close,
    Open(Entry),
    /// The tree's stop, close, rename, or schedule for this entry.
    Act(Action, Entry),
    /// Type into the selected window's terminal.
    Type,
}

/// The board and the overview, each as read or why not.
struct Read {
    canvas: Result<Value, String>,
    overview: Result<Value, String>,
    /// Who manages whom, for the tags on names; unchanged when unread.
    teams: Option<team::Roster>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Board,
    List,
}

/// The worker, which the overview's changes go through.
#[derive(Clone)]
enum Worker {
    Socket(PathBuf),
    /// Records calls instead, answering `list_agents` with its agents.
    #[cfg(test)]
    Log(Arc<Mutex<Vec<(String, Value)>>>, Value),
}

impl Worker {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        match self {
            Self::Socket(socket) => crate::server::shared(socket)
                .and_then(|server| server.call(method, params))
                .map_err(|error| format!("{error:#}")),
            #[cfg(test)]
            Self::Log(log, agents) => {
                log.lock()
                    .unwrap()
                    .push((method.to_owned(), params.clone()));
                Ok(match method {
                    "list_agents" => agents.clone(),
                    "send_message" => json!({"submitted": true}),
                    "interrupt_agent" => json!({"id": params["id"], "interrupt_sent": true}),
                    _ => json!({}),
                })
            }
        }
    }
}

/// A message for one agent, written in a box on the board.
struct Prompt {
    process_key: String,
    pid: u32,
    title: String,
    text: String,
    /// Sent and waiting for the worker; nothing more is typed or sent.
    sending: Option<mpsc::Receiver<Result<String, (String, bool)>>>,
}

/// The agent the owner acts on, as the board or the list shows it: live,
/// or ended on the board.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chosen {
    /// Its window's key, its conversation's.
    key: String,
    process_key: String,
    pid: u32,
    title: String,
    /// Its overview state, as `running`, `idle`, or `exited`.
    state: String,
    /// Its tmux pane, or empty outside tmux.
    pane: String,
    project: String,
}

/// A window's actions, in the apps' order with Interrupt first, and what
/// each says. Each is the overview's own key's action, so it does what that
/// key does.
const MENU: [(Action, &str); 10] = [
    (Action::Interrupt, "Interrupt"),
    (Action::Confirm, "Open its pane"),
    (Action::Prompt, "Message"),
    (Action::PreviewEnter, "Type into its terminal"),
    (Action::Rename, "Rename"),
    (Action::Schedule, "Schedule"),
    (Action::ProjectColor, "Project color…"),
    (Action::Mute, "Mute or unmute"),
    (Action::Stop, "Stop"),
    (Action::Close, "Close its terminal"),
];

/// The actions menu's items for an agent in overview `state`, with a tmux
/// pane or not, on the board or the compact list: each with its label and
/// whether it can act. Interrupt only while it runs, as in the apps, and
/// typing only into a pane on the board; an ended agent is restored,
/// colored, or deleted from the history.
pub(crate) fn menu_items(
    state: &str,
    pane: bool,
    board: bool,
) -> Vec<(Action, &'static str, bool)> {
    let ended = state == "exited";
    MENU.iter()
        .map(|&(action, label)| {
            let enabled = match action {
                Action::Confirm | Action::ProjectColor | Action::Close => true,
                _ if ended => false,
                Action::Interrupt => state == "running",
                Action::PreviewEnter => pane && board,
                _ => true,
            };
            let label = match action {
                Action::Confirm if ended => "Restore its conversation",
                Action::Close if ended => "Delete it from the history",
                _ => label,
            };
            (action, label, enabled)
        })
        .collect()
}

/// The menu's rows, each an item's index or `None` for a separator: after
/// Interrupt, and before Stop and Close, as the apps part them.
fn menu_rows() -> Vec<Option<usize>> {
    MENU.iter()
        .enumerate()
        .flat_map(|(index, (action, _))| {
            let part = matches!(action, Action::Confirm | Action::Stop);
            part.then_some(None).into_iter().chain([Some(index)])
        })
        .collect()
}

/// The actions menu for one agent, which closes when another takes its
/// place.
struct Menu {
    key: String,
    process_key: String,
    pid: u32,
    /// The item Enter picks.
    selected: usize,
    /// Opened by a right-click here; otherwise beside the window.
    at: Option<(u16, u16)>,
}

/// The panes to capture, by pane ID, and how often.
type Wanted = (Vec<(String, TerminalRef)>, Duration);

/// What a save changes, which the board shows until the worker has it.
enum Change {
    Moves(Vec<Move>),
    /// A project's color.
    Color(String),
}

/// A save's change, and whether the worker took it.
type Saved = (Change, Result<(), String>);

/// The 12 project colors in two rows of six, in hue order.
const SWATCH_ROW: u8 = 6;

/// A project's color picker: the color its frame showed when it opened,
/// and the one chosen, which its frame shows meanwhile.
struct Picker {
    project: String,
    current: u8,
    selected: u8,
}

/// The board's live terminals: which panes to capture and how often, and
/// each one's newest capture.
struct Captures {
    wanted: Arc<Mutex<Wanted>>,
    shots: Arc<Mutex<HashMap<String, Result<Preview, String>>>>,
}

/// Where the last drawing put the board and the list.
#[derive(Clone, Copy, Debug, Default)]
struct Shown {
    compact: bool,
    board: Rect,
    list: Rect,
}

/// A jump hint being typed, against the hints shown as it began.
struct Jump {
    input: String,
    /// Each window's key and its hint.
    hints: Vec<(String, String)>,
}

pub(crate) struct Screen {
    results: mpsc::Receiver<Read>,
    refresh: mpsc::SyncSender<()>,
    stop: Arc<AtomicBool>,
    worker: Worker,
    overview: Option<Value>,
    error: Option<String>,
    canvas: Canvas,
    /// Who manages whom, as the worker last listed its agents and history.
    teams: team::Roster,
    canvas_error: Option<String>,
    read: bool,
    /// The list's selected entry.
    selected: usize,
    focus: Focus,
    /// The owner showed or hid the panel; otherwise it follows the width.
    panel: Option<bool>,
    prompt: Option<Prompt>,
    /// A window's actions menu.
    menu: Option<Menu>,
    /// Where the menu's rows were last drawn.
    menu_area: Cell<Rect>,
    /// A project's color picker.
    picker: Option<Picker>,
    /// Where the picker and each of its swatches were last drawn.
    picker_area: Cell<Rect>,
    swatches: RefCell<Vec<(Rect, u8)>>,
    /// An interrupt sent and waiting for the worker.
    interrupting: Option<mpsc::Receiver<Result<String, String>>>,
    /// Asking whether to tidy the board.
    tidy: bool,
    help: bool,
    saving: Vec<mpsc::Receiver<Saved>>,
    /// The overview's own latest outcome, an error when `true`.
    status: Option<(String, bool)>,
    /// Opened on its own, as by Alt+w: leaving it closes the chooser.
    pub(crate) standalone: bool,
    /// The board shows every recently ended agent, not only those that
    /// started live ones; the reader asks for them.
    ended: Arc<AtomicBool>,
    /// The owner's choice of `ended` is remembered.
    remembers: bool,
    captures: Captures,
    /// The list's columns as last drawn, for the mouse.
    drawn: RefCell<Vec<Column>>,
    shown: Cell<Shown>,
    /// Where the selected window's terminal was last drawn at full size.
    terminal: Cell<Rect>,
    /// The panes of the windows last drawn with a terminal.
    panes: RefCell<Vec<(String, u32)>>,
    /// The jump hints last drawn on the board, each window's key and hint.
    hints: RefCell<Vec<(String, String)>>,
    jump: Option<Jump>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Screen {
    pub(crate) fn new(
        hosts: crate::host::Hosts,
        standalone: bool,
        wake: Option<mpsc::SyncSender<()>>,
    ) -> Self {
        let socket = crate::host::Host::socket(&hosts).to_path_buf();
        let socket = socket.as_path();
        let (sender, results) = mpsc::sync_channel(1);
        let (refresh, requests) = mpsc::sync_channel(1);
        let mut screen = Self::with(
            results,
            refresh,
            Worker::Socket(socket.to_owned()),
            standalone,
        );
        screen.remembers = true;
        screen.ended.store(
            crate::ui::remembered(ENDED).unwrap_or(false),
            Ordering::Release,
        );
        let (socket, stopping, waking) = (socket.to_owned(), screen.stop.clone(), wake.clone());
        let ended = screen.ended.clone();
        let _ = std::thread::Builder::new()
            .name("overview".into())
            .spawn(move || {
                watch(
                    &socket,
                    &sender,
                    &requests,
                    &stopping,
                    &ended,
                    waking.as_ref(),
                )
            });
        let (wanted, shots, stopping) = (
            screen.captures.wanted.clone(),
            screen.captures.shots.clone(),
            screen.stop.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("overview-capture".into())
            .spawn(move || capture(&hosts, &wanted, &shots, &stopping, wake.as_ref()));
        screen
    }

    fn with(
        results: mpsc::Receiver<Read>,
        refresh: mpsc::SyncSender<()>,
        worker: Worker,
        standalone: bool,
    ) -> Self {
        Self {
            results,
            refresh,
            stop: Arc::new(AtomicBool::new(false)),
            worker,
            overview: None,
            teams: team::Roster::default(),
            error: None,
            canvas: Canvas::new(),
            canvas_error: None,
            read: false,
            selected: 0,
            focus: Focus::Board,
            panel: None,
            prompt: None,
            menu: None,
            menu_area: Cell::default(),
            picker: None,
            picker_area: Cell::default(),
            swatches: RefCell::default(),
            interrupting: None,
            tidy: false,
            help: false,
            saving: Vec::new(),
            status: None,
            standalone,
            ended: Arc::new(AtomicBool::new(false)),
            remembers: false,
            captures: Captures {
                wanted: Arc::new(Mutex::new((Vec::new(), Duration::from_millis(100)))),
                shots: Arc::new(Mutex::new(HashMap::new())),
            },
            drawn: Default::default(),
            shown: Default::default(),
            terminal: Default::default(),
            panes: Default::default(),
            hints: Default::default(),
            jump: None,
        }
    }

    pub(crate) fn poll(&mut self) {
        while let Ok(read) = self.results.try_recv() {
            self.read = true;
            if let Some(teams) = read.teams {
                self.teams = teams;
            }
            match read.canvas.and_then(|value| Board::parse(&value)) {
                Ok(board) => {
                    self.canvas.update(board);
                    self.canvas_error = None;
                }
                Err(error) => self.canvas_error = Some(error),
            }
            match read.overview {
                Ok(overview) => {
                    // Keep the same entry selected as the lists change.
                    let current = self.entries().get(self.selected).cloned();
                    self.overview = Some(overview);
                    self.error = None;
                    let entries = self.entries();
                    self.selected = current
                        .and_then(|entry| entries.iter().position(|other| *other == entry))
                        .unwrap_or(self.selected)
                        .min(entries.len().saturating_sub(1));
                }
                Err(error) => self.error = Some(error),
            }
        }
        let mut saved = false;
        let mut failures = Vec::new();
        self.saving.retain(|receiver| match receiver.try_recv() {
            Ok((_, Ok(()))) => {
                saved = true;
                false
            }
            Ok((change, Err(error))) => {
                failures.push((change, error));
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        for (change, error) in failures {
            match change {
                Change::Moves(moves) => self.canvas.failed(&moves),
                Change::Color(project) => self.canvas.color_failed(&project),
            }
            self.status = Some((format!("Not saved, and not tried again: {error}"), true));
        }
        if saved {
            // The worker has it: read the board it keeps now.
            let _ = self.refresh.try_send(());
        }
        let sent = self
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.sending.as_ref())
            .and_then(|receiver| receiver.try_recv().ok());
        match sent {
            Some(Ok(notice)) => {
                self.prompt = None;
                self.status = Some((notice, false));
            }
            // A refusal keeps the message to send again; an uncertain send
            // closes it, so nothing is sent twice by accident.
            Some(Err((error, keep))) => {
                if keep {
                    if let Some(prompt) = &mut self.prompt {
                        prompt.sending = None;
                    }
                } else {
                    self.prompt = None;
                }
                self.status = Some((error, true));
            }
            None => {}
        }
        match self.interrupting.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(result)) => {
                self.interrupting = None;
                self.status = Some(match result {
                    Ok(notice) => (notice, false),
                    Err(error) => (error, true),
                });
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.interrupting = None,
            _ => {}
        }
        // A menu never acts for an agent that took its window's place.
        if self.menu.is_some() && self.menu_agent().is_none() {
            self.menu = None;
            self.status = Some(("That agent is gone; its actions menu closed.".into(), true));
        }
        // Nor does a picker color a project that left the board.
        if let Some(picker) = &self.picker
            && self.canvas.color(&picker.project).is_none()
        {
            let project = picker.project.clone();
            self.close_picker();
            self.status = Some((
                format!("{project} left the board; its color picker closed."),
                true,
            ));
        }
    }

    /// Asks for these panes' terminals every `interval`; the rest stop.
    pub(crate) fn want(&self, panes: Vec<(String, TerminalRef)>, interval: Duration) {
        if let Ok(mut wanted) = self.captures.wanted.lock() {
            *wanted = (panes, interval);
        }
    }

    /// The panes and processes of the windows last drawn with a terminal.
    pub(crate) fn on_screen(&self) -> Vec<(String, u32)> {
        self.panes.borrow().clone()
    }

    pub(crate) fn zoom(&self) -> f64 {
        self.canvas.zoom()
    }

    /// Where the selected window's terminal was last drawn at full size;
    /// empty when it was not.
    pub(crate) fn terminal_area(&self) -> Rect {
        self.terminal.get()
    }

    /// The selected window's pane and process, to type into.
    pub(crate) fn typing_target(&self) -> Option<(String, u32)> {
        let window = self.canvas.selected().filter(|window| window.live())?;
        (!window.pane.is_empty()).then(|| (window.pane.clone(), window.pid))
    }

    fn compact(&self) -> bool {
        self.shown.get().compact
    }

    /// The list has the keyboard: alone, or the panel's focus.
    fn listing(&self) -> bool {
        let shown = self.shown.get();
        shown.compact || (self.focus == Focus::List && !shown.list.is_empty())
    }

    /// The live sections the list shows: on a compact terminal, every agent
    /// too, since no board shows them.
    fn live_sections(&self) -> &'static [&'static str] {
        if self.compact() {
            &["attention", "running", "ready"]
        } else {
            &["attention"]
        }
    }

    /// Every list entry with its live agent, in drawing order: live agents,
    /// schedules, tasks, then ended conversations.
    fn listed(&self) -> Vec<(Entry, Option<&Value>)> {
        let Some(overview) = &self.overview else {
            return Vec::new();
        };
        let agent = |agent: &Value, exited| Entry::Agent {
            pid: agent_pid(agent),
            provider: text(&agent["provider"]).to_owned(),
            pane: text(&agent["pane"]).to_owned(),
            exited,
        };
        let mut listed = Vec::new();
        for key in self.live_sections() {
            for value in list(&overview[*key]) {
                listed.push((agent(value, false), Some(value)));
            }
            // Project files that need the owner follow the agents that do.
            if *key == "attention" {
                for file in list(&overview["project_files"]) {
                    listed.push((Entry::ProjectFile(text(&file["folder"]).to_owned()), None));
                }
            }
        }
        let schedules = &overview["schedules"];
        for schedule in list(&schedules["next"])
            .iter()
            .chain(list(&schedules["problems"]))
        {
            listed.push((Entry::Schedule(text(&schedule["id"]).to_owned()), None));
        }
        for task in list(&overview["tasks"]["items"]) {
            listed.push((Entry::Task(text(&task["id"]).to_owned()), None));
        }
        for value in list(&overview["ended"]) {
            listed.push((agent(value, true), None));
        }
        listed
    }

    fn entries(&self) -> Vec<Entry> {
        self.listed().into_iter().map(|(entry, _)| entry).collect()
    }

    /// Each entry's section, in drawing order.
    fn sections(&self) -> Vec<usize> {
        let Some(overview) = &self.overview else {
            return Vec::new();
        };
        let schedules = &overview["schedules"];
        let sizes = self
            .live_sections()
            .iter()
            .flat_map(|key| {
                let files = (*key == "attention").then(|| list(&overview["project_files"]).len());
                [Some(list(&overview[*key]).len()), files]
            })
            .flatten()
            .chain([
                list(&schedules["next"]).len() + list(&schedules["problems"]).len(),
                list(&overview["tasks"]["items"]).len(),
                list(&overview["ended"]).len(),
            ]);
        sizes
            .enumerate()
            .flat_map(|(section, size)| std::iter::repeat_n(section, size))
            .collect()
    }

    /// The first entry of the next section, or with `back` of the previous
    /// one, wrapping around.
    fn jump(&mut self, back: bool) {
        let sections = self.sections();
        let Some(&current) = sections.get(self.selected) else {
            return;
        };
        let starts: Vec<usize> = (0..sections.len())
            .filter(|&index| index == 0 || sections[index] != sections[index - 1])
            .collect();
        let here = starts
            .iter()
            .rposition(|&start| sections[start] == current)
            .unwrap_or(0);
        let next = if back {
            (here + starts.len() - 1) % starts.len()
        } else {
            (here + 1) % starts.len()
        };
        self.selected = starts[next];
    }

    /// The entry the owner acts on: the board's selected window, ended
    /// agent, or note's schedule, or the list's selection.
    fn target(&self) -> Option<Entry> {
        if self.listing() {
            return self.entries().get(self.selected).cloned();
        }
        let window = self.canvas.selected()?;
        if window.note.is_some() {
            return window.schedule().map(|id| Entry::Schedule(id.to_owned()));
        }
        if window.exited {
            return Some(Entry::Ended(window.conversation_key.clone()));
        }
        Some(Entry::Agent {
            pid: window.pid,
            provider: window.provider.clone(),
            pane: window.pane.clone(),
            exited: false,
        })
    }

    /// The selected agent: the board's window, live or ended, or the list's
    /// live entry; never a note.
    fn chosen(&self) -> Option<Chosen> {
        if self.listing() {
            let (_, agent) = self.listed().into_iter().nth(self.selected)?;
            let agent = agent?;
            let title = match text(&agent["title"]) {
                "" => dialog::provider_name(
                    Provider::parse(text(&agent["provider"])).unwrap_or(Provider::Codex),
                ),
                title => title,
            };
            return Some(Chosen {
                key: text(&agent["conversation_key"]).to_owned(),
                process_key: text(&agent["process_key"]).to_owned(),
                pid: agent_pid(agent),
                title: title.to_owned(),
                state: text(&agent["state"]).to_owned(),
                pane: text(&agent["pane"]).to_owned(),
                project: text(&agent["project"]).to_owned(),
            });
        }
        let window = self
            .canvas
            .selected()
            .filter(|window| window.note.is_none())?;
        Some(Chosen {
            key: window.key.clone(),
            process_key: window.process_key.clone(),
            pid: window.pid,
            title: window.name().to_owned(),
            state: window.state.clone(),
            pane: window.pane.clone(),
            project: window.project.clone(),
        })
    }

    /// The selected live agent's process, pid, and title, for a message.
    fn recipient(&self) -> Option<(String, u32, String)> {
        self.chosen()
            .filter(|agent| agent.state != "exited")
            .map(|agent| (agent.process_key, agent.pid, agent.title))
    }

    /// The open menu's agent, while it is still the one selected.
    fn menu_agent(&self) -> Option<Chosen> {
        let menu = self.menu.as_ref()?;
        self.chosen().filter(|agent| {
            agent.key == menu.key && agent.process_key == menu.process_key && agent.pid == menu.pid
        })
    }

    /// The selected window is a note.
    fn on_note(&self) -> bool {
        !self.listing()
            && self
                .canvas
                .selected()
                .is_some_and(|window| window.note.is_some())
    }

    /// Opens the actions menu for the selected agent, at a right-click or
    /// beside its window, with Open picked.
    fn open_menu(&mut self, at: Option<(u16, u16)>) {
        if self.on_note() {
            self.status = Some(self.note_notice());
            return;
        }
        match self.chosen() {
            Some(agent) => {
                self.menu = Some(Menu {
                    key: agent.key,
                    process_key: agent.process_key,
                    pid: agent.pid,
                    selected: MENU
                        .iter()
                        .position(|(action, _)| *action == Action::Confirm)
                        .unwrap_or_default(),
                    at,
                })
            }
            None => self.status = Some(("Select a live agent for its actions.".into(), true)),
        }
    }

    /// Arrows move between the items that can act, Enter picks one, each
    /// item's own key picks it, and Esc closes the menu.
    fn menu_key(&mut self, action: Option<Action>) -> Outcome {
        let Some(agent) = self.menu_agent() else {
            self.menu = None;
            return Outcome::Stay;
        };
        let items = menu_items(&agent.state, !agent.pane.is_empty(), !self.compact());
        let Some(menu) = &mut self.menu else {
            return Outcome::Stay;
        };
        let count = items.len();
        let enabled: Vec<usize> = (0..count).filter(|&index| items[index].2).collect();
        // The nearest item that can act, that way, wrapping around.
        let step = |from: usize, forward: bool| {
            (1..=count)
                .map(|offset| {
                    if forward {
                        (from + offset) % count
                    } else {
                        (from + count - offset) % count
                    }
                })
                .find(|index| items[*index].2)
                .unwrap_or(from)
        };
        match action {
            Some(Action::Cancel | Action::Quit | Action::Actions) => self.menu = None,
            Some(Action::Down | Action::NextProject) => menu.selected = step(menu.selected, true),
            Some(Action::Up | Action::PreviousProject) => {
                menu.selected = step(menu.selected, false)
            }
            Some(Action::First) => menu.selected = enabled.first().copied().unwrap_or(0),
            Some(Action::Last) => menu.selected = enabled.last().copied().unwrap_or(0),
            Some(Action::Confirm) => {
                let picked = items[menu.selected.min(count - 1)].0;
                return self.pick(picked);
            }
            Some(action) if items.iter().any(|item| item.0 == action) => {
                return self.pick(action);
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// Closes the menu and does what the item's own key does: the menu
    /// itself sends nothing.
    fn pick(&mut self, action: Action) -> Outcome {
        self.menu = None;
        self.act(action)
    }

    /// What a note does, said when another key was pressed on it.
    fn note_notice(&self) -> (String, bool) {
        (
            "A schedule started the agents under this note; open it to see the schedule.".into(),
            true,
        )
    }

    /// The selected window's project, or the list's agent's.
    fn project(&self) -> Option<String> {
        if self.listing() {
            return self.chosen().map(|agent| agent.project);
        }
        self.canvas.selected().map(|window| window.project.clone())
    }

    /// What the overview's keys do for the selected agent: open, message,
    /// type, interrupt, and the tree's stop, close, rename, and schedule.
    /// An ended agent is restored or deleted from the history, and a note
    /// opens its schedule; either takes its project's color.
    fn act(&mut self, action: Action) -> Outcome {
        if !matches!(action, Action::Confirm | Action::ProjectColor) {
            if self.on_note() {
                self.status = Some(self.note_notice());
                return Outcome::Stay;
            }
            if action != Action::Close
                && let Some(agent) = self.chosen().filter(|agent| agent.state == "exited")
            {
                self.status = Some((
                    format!("{} has ended; open it to restore it.", agent.title),
                    true,
                ));
                return Outcome::Stay;
            }
        }
        match action {
            Action::Prompt => match self.recipient() {
                Some((process_key, pid, title)) => {
                    self.prompt = Some(Prompt {
                        process_key,
                        pid,
                        title,
                        text: String::new(),
                        sending: None,
                    })
                }
                None => self.status = Some(("Select a live agent to message.".into(), true)),
            },
            Action::Interrupt => self.interrupt(),
            Action::ProjectColor => match self.project() {
                Some(project) => self.open_picker(project),
                None => self.status = Some(("Select a window to color its project.".into(), true)),
            },
            Action::Stop | Action::Close | Action::Rename | Action::Schedule | Action::Mute => {
                if let Some(entry) = self.target() {
                    return Outcome::Act(action, entry);
                }
            }
            Action::PreviewEnter => {
                if self.listing() {
                    self.follow_list();
                }
                if self.compact() || self.typing_target().is_none() {
                    self.status = Some((
                        "Select a window on the board whose agent runs in a tmux pane.".into(),
                        true,
                    ));
                    return Outcome::Stay;
                }
                self.focus = Focus::Board;
                // Typing needs the terminal at full size.
                if self.canvas.zoom() < 1.0 {
                    self.canvas.full_size();
                } else {
                    self.canvas.reveal();
                }
                return Outcome::Type;
            }
            Action::Confirm => {
                if let Some(entry) = self.target() {
                    return Outcome::Open(entry);
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// Asks the worker to end the selected agent's running turn. Only while
    /// it runs: idle, or with a question or approval, nothing is sent.
    fn interrupt(&mut self) {
        let Some(agent) = self.chosen() else {
            self.status = Some(("Select a live agent to interrupt.".into(), true));
            return;
        };
        if agent.state != "running" {
            self.status = Some((
                format!("{} isn't working on a turn; nothing was sent.", agent.title),
                true,
            ));
            return;
        }
        if self.interrupting.is_some() {
            return;
        }
        let worker = self.worker.clone();
        let (sender, receiver) = mpsc::channel();
        self.status = Some((format!("Interrupting {}…", agent.title), false));
        std::thread::spawn(move || {
            let _ = sender.send(interrupt(
                &worker,
                &agent.process_key,
                agent.pid,
                &agent.title,
            ));
        });
        self.interrupting = Some(receiver);
    }

    /// The board follows the list to the selected live agent's window.
    fn follow_list(&mut self) {
        let process = self
            .listed()
            .into_iter()
            .nth(self.selected)
            .and_then(|(_, agent)| agent)
            .map(|agent| text(&agent["process_key"]).to_owned());
        if let Some(process) = process.filter(|process| !process.is_empty()) {
            self.canvas.select_process(&process);
        }
    }

    fn save(&mut self, method: &'static str, params: Value, change: Change) {
        let (sender, receiver) = mpsc::channel();
        let worker = self.worker.clone();
        std::thread::spawn(move || {
            let result = worker.call(method, params).map(|_| ());
            let _ = sender.send((change, result));
        });
        self.saving.push(receiver);
    }

    fn save_moves(&mut self, moves: Vec<Move>) {
        let mut params = self.board_params();
        params["moves"] = moves
            .iter()
            .map(|change| json!({"key": change.key, "x": change.x, "y": change.y}))
            .collect();
        self.save("canvas_move", params, Change::Moves(moves));
    }

    /// The board's own parameters, as it shows now.
    fn board_params(&self) -> Value {
        board_params(self.ended.load(Ordering::Acquire))
    }

    /// Shows every recently ended agent on the board, or again only those
    /// that started live ones; remembered.
    fn toggle_ended(&mut self) {
        let ended = !self.ended.load(Ordering::Acquire);
        self.ended.store(ended, Ordering::Release);
        if self.remembers {
            crate::ui::remember(ENDED, ended);
        }
        let _ = self.refresh.try_send(());
        self.status = Some((
            if ended {
                "The board shows every recently ended agent."
            } else {
                "The board shows only the ended agents that started live ones."
            }
            .into(),
            false,
        ));
    }

    /// Opens the color picker for a project on the board, its color now
    /// chosen.
    fn open_picker(&mut self, project: String) {
        let Some(color) = self.canvas.color(&project) else {
            self.status = Some((format!("{project} has no frame on the board."), true));
            return;
        };
        self.menu = None;
        self.picker = Some(Picker {
            project,
            current: color,
            selected: color,
        });
    }

    /// Closes the picker; its project's frame shows its own color again.
    fn close_picker(&mut self) {
        self.picker = None;
        self.canvas.preview_color(None);
    }

    /// Chooses a color in the picker, which its frame shows meanwhile.
    fn choose_color(&mut self, color: u8) {
        if let Some(picker) = &mut self.picker {
            picker.selected = color % 12;
            let preview = (picker.project.clone(), picker.selected);
            self.canvas.preview_color(Some(preview));
        }
    }

    /// Gives the picker's project its chosen color through the worker's
    /// `canvas_color`, then rereads the board; the frame shows it until
    /// then. The color it has already is not sent.
    fn apply_color(&mut self) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        self.canvas.preview_color(None);
        if picker.selected == picker.current {
            return;
        }
        self.canvas.hold_color(&picker.project, picker.selected);
        // Another person's shared project goes by its own name and theirs.
        let arguments = match self.canvas.shared(&picker.project) {
            Some((person, project)) => {
                json!({"project": project, "person": person, "color": picker.selected})
            }
            None => json!({"project": picker.project, "color": picker.selected}),
        };
        self.save("canvas_color", arguments, Change::Color(picker.project));
    }

    /// Arrows move between the colors, a row of six up or down, Enter
    /// applies the chosen one, and Esc or the picker's own key puts the
    /// frame's color back.
    fn picker_key(&mut self, action: Option<Action>) {
        let Some(picker) = &self.picker else {
            return;
        };
        let step = |by: i32| (i32::from(picker.selected) + by).rem_euclid(12) as u8;
        let row = i32::from(SWATCH_ROW);
        let color = match action {
            Some(Action::Collapse | Action::PreviousProject) => step(-1),
            Some(Action::Expand | Action::NextProject) => step(1),
            Some(Action::Up) => step(-row),
            Some(Action::Down) => step(row),
            Some(Action::First) => 0,
            Some(Action::Last) => 11,
            Some(Action::Confirm) => return self.apply_color(),
            Some(Action::Cancel | Action::Quit | Action::ProjectColor) => {
                return self.close_picker();
            }
            _ => return,
        };
        self.choose_color(color);
    }

    /// Sends the written message the guarded way: the worker revalidates the
    /// exact agent and refuses approvals, questions, and unknown states.
    fn send(&mut self) {
        let worker = self.worker.clone();
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let text = prompt.text.trim().to_owned();
        if text.is_empty() || prompt.sending.is_some() {
            return;
        }
        let (process, pid, title) = (prompt.process_key.clone(), prompt.pid, prompt.title.clone());
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(deliver(&worker, &process, pid, &title, &text));
        });
        prompt.sending = Some(receiver);
    }

    pub(crate) fn paste(&mut self, pasted: &str) {
        if let Some(prompt) = self.prompt.as_mut().filter(|p| p.sending.is_none()) {
            prompt.text.push_str(&dialog::pasted_line(pasted));
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys) -> Outcome {
        self.status = None;
        let action = keys.board_action(key);
        if self.help {
            if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                self.help = false;
            }
            return Outcome::Stay;
        }
        if self.tidy {
            match action {
                Some(Action::Confirm) => {
                    self.tidy = false;
                    self.canvas.before_tidy();
                    let params = self.board_params();
                    self.save("canvas_tidy", params, Change::Moves(Vec::new()));
                }
                Some(Action::Cancel | Action::Quit) => self.tidy = false,
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.prompt.is_some() {
            self.prompt_key(key, action);
            return Outcome::Stay;
        }
        if self.canvas.moving().is_some() {
            self.move_key(action);
            return Outcome::Stay;
        }
        if self.picker.is_some() {
            self.picker_key(action);
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            return self.menu_key(action);
        }
        if self.jump.is_some() {
            self.jump_key(key, action);
            return Outcome::Stay;
        }
        if action.is_none()
            && let Some(letter) = plain(key)
            && self.start_jump(letter)
        {
            return Outcome::Stay;
        }
        match action {
            Some(Action::Cancel | Action::Quit | Action::Overview) => return Outcome::Close,
            Some(Action::Help) => self.help = true,
            Some(Action::Actions) => self.open_menu(None),
            Some(Action::Exited) => self.toggle_ended(),
            Some(Action::Panel) if !self.compact() => {
                let shown = !self.shown.get().list.is_empty();
                self.panel = Some(!shown);
                if shown {
                    self.focus = Focus::Board;
                }
            }
            Some(Action::FocusHistory) if !self.compact() && !self.shown.get().list.is_empty() => {
                self.focus = match self.focus {
                    Focus::Board => Focus::List,
                    Focus::List => Focus::Board,
                };
            }
            Some(action) if MENU.iter().any(|(item, _)| *item == action) => {
                return self.act(action);
            }
            _ if self.listing() => self.list_key(action),
            _ => self.board_key(action),
        }
        Outcome::Stay
    }

    fn list_key(&mut self, action: Option<Action>) {
        let count = self.entries().len();
        match action {
            Some(Action::Down) if count > 0 => self.selected = (self.selected + 1) % count,
            Some(Action::Up) if count > 0 => self.selected = (self.selected + count - 1) % count,
            Some(Action::NextProject) => self.jump(false),
            Some(Action::PreviousProject) => self.jump(true),
            Some(Action::First) => self.selected = 0,
            Some(Action::Last) => self.selected = count.saturating_sub(1),
            Some(Action::PageDown) => {
                self.selected = (self.selected + 10).min(count.saturating_sub(1))
            }
            Some(Action::PageUp) => self.selected = self.selected.saturating_sub(10),
            _ => return,
        }
        self.follow_list();
    }

    fn board_key(&mut self, action: Option<Action>) {
        let board = self.shown.get().board;
        let page = i32::from(board.height.saturating_sub(4).max(1));
        let canvas = &mut self.canvas;
        match action {
            Some(Action::Down) => canvas.step(0, 1),
            Some(Action::Up) => canvas.step(0, -1),
            Some(Action::Collapse) => canvas.step(-1, 0),
            Some(Action::Expand) => canvas.step(1, 0),
            Some(Action::NextProject) => canvas.next_frame(false),
            Some(Action::PreviousProject) => canvas.next_frame(true),
            Some(Action::PanLeft) => canvas.pan(-8, 0),
            Some(Action::PanRight) => canvas.pan(8, 0),
            Some(Action::PanUp) => canvas.pan(0, -4),
            Some(Action::PanDown) => canvas.pan(0, 4),
            Some(Action::PageDown) => canvas.pan(0, page),
            Some(Action::PageUp) => canvas.pan(0, -page),
            Some(Action::ZoomIn) => canvas.zoom_step(true),
            Some(Action::ZoomOut) => canvas.zoom_step(false),
            Some(Action::ZoomFit) => canvas.toggle_fit(),
            Some(action @ (Action::MoveWindow | Action::MoveFrame)) => {
                if !canvas.start_move(action == Action::MoveFrame) {
                    self.status = Some(("Select a window to move.".into(), true));
                }
            }
            Some(Action::Tidy) if !canvas.windows().is_empty() => self.tidy = true,
            Some(Action::Undo) => match canvas.undo() {
                Some(moves) => self.save_moves(moves),
                None => self.status = Some(("Nothing to undo.".into(), false)),
            },
            Some(Action::Redo) => match canvas.redo() {
                Some(moves) => self.save_moves(moves),
                None => self.status = Some(("Nothing to redo.".into(), false)),
            },
            _ => {}
        }
    }

    /// Starts a jump hint with its first letter, when a hint on the board
    /// starts with it.
    fn start_jump(&mut self, letter: char) -> bool {
        let hints = self.hints.borrow().clone();
        if !hints.iter().any(|(_, hint)| hint.starts_with(letter)) {
            return false;
        }
        self.jump = Some(Jump {
            input: letter.to_string(),
            hints,
        });
        self.finish_jump();
        true
    }

    /// The rest of a hint; Backspace takes a letter back, and any other key
    /// stops the jump.
    fn jump_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(jump) = &mut self.jump else {
            return;
        };
        match plain(key) {
            Some(letter) if letter.is_ascii_alphanumeric() => jump.input.push(letter),
            _ if action == Some(Action::Backspace) && jump.input.len() > 1 => {
                jump.input.pop();
            }
            _ => self.jump = None,
        }
        self.finish_jump();
    }

    /// A whole hint selects its window, and nothing else: the view stays and
    /// Enter opens it. A hint none starts with ends the jump.
    fn finish_jump(&mut self) {
        let Some(jump) = &self.jump else {
            return;
        };
        if let Some((key, _)) = jump.hints.iter().find(|(_, hint)| *hint == jump.input) {
            let key = key.clone();
            self.jump = None;
            self.canvas.select(&key);
        } else if !jump
            .hints
            .iter()
            .any(|(_, hint)| hint.starts_with(jump.input.as_str()))
        {
            self.jump = None;
        }
    }

    /// The board's jump hints: those a jump began with while one is typed,
    /// else one for each window in view while the board has the keyboard.
    fn board_hints(&self, keys: &Keys, typing: bool) -> Vec<(String, String)> {
        if let Some(jump) = &self.jump {
            return jump.hints.clone();
        }
        let quiet = typing
            || self.listing()
            || self.help
            || self.tidy
            || self.prompt.is_some()
            || self.menu.is_some()
            || self.picker.is_some()
            || self.canvas.moving().is_some();
        if quiet {
            return Vec::new();
        }
        let windows = self.canvas.in_view();
        let count = windows.len();
        windows
            .into_iter()
            .enumerate()
            .map(|(index, key)| (key, keys.board_hint(index, count)))
            .filter(|(_, hint)| !hint.is_empty())
            .collect()
    }

    /// Arrows move the windows a step, the pan keys five; Enter drops them
    /// and Esc puts them back.
    fn move_key(&mut self, action: Option<Action>) {
        let (fine, coarse) = (self.canvas.nudge_step(false), self.canvas.nudge_step(true));
        let shift = match action {
            Some(Action::Down) => (0, fine.1),
            Some(Action::Up) => (0, -fine.1),
            Some(Action::Collapse) => (-fine.0, 0),
            Some(Action::Expand) => (fine.0, 0),
            Some(Action::PanDown) => (0, coarse.1),
            Some(Action::PanUp) => (0, -coarse.1),
            Some(Action::PanLeft) => (-coarse.0, 0),
            Some(Action::PanRight) => (coarse.0, 0),
            Some(Action::ZoomIn) => return self.canvas.zoom_step(true),
            Some(Action::ZoomOut) => return self.canvas.zoom_step(false),
            Some(Action::Confirm) => {
                if let Some(moves) = self.canvas.drop_move() {
                    self.save_moves(moves);
                }
                return;
            }
            Some(Action::Cancel) => return self.canvas.cancel_move(),
            _ => return,
        };
        self.canvas.nudge(shift.0, shift.1);
    }

    /// Plain characters type themselves; the configured keys send, clear,
    /// and cancel.
    fn prompt_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        if prompt.sending.is_some() {
            return;
        }
        if let KeyCode::Char(character) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            prompt.text.push(character);
            return;
        }
        match action {
            Some(Action::Cancel) => self.prompt = None,
            Some(Action::Confirm) => self.send(),
            Some(Action::Backspace) => {
                prompt.text.pop();
            }
            Some(Action::ClearInput) => prompt.text.clear(),
            _ => {}
        }
    }

    /// A click on an open picker's swatch applies its color, and anywhere
    /// else puts the frame's back; a click on an open menu's item picks it,
    /// and anywhere else closes it. On the board, a right-click on a window
    /// opens its actions menu there, on a frame's header its color picker,
    /// and the rest is the board's; in the list, a click selects the entry
    /// under it and the wheel moves the selection.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent) -> Outcome {
        if self.help || self.tidy || self.prompt.is_some() {
            return Outcome::Stay;
        }
        let position = Position::new(mouse.column, mouse.row);
        if self.picker.is_some() {
            let swatch = self
                .swatches
                .borrow()
                .iter()
                .find(|(area, _)| area.contains(position))
                .map(|(_, color)| *color);
            match (mouse.kind, swatch) {
                (MouseEventKind::Moved, Some(color)) => self.choose_color(color),
                (MouseEventKind::Down(MouseButton::Left), Some(color)) => {
                    self.choose_color(color);
                    self.apply_color();
                }
                (MouseEventKind::Down(_), _) if self.picker_area.get().contains(position) => {}
                (MouseEventKind::Down(_), _) => self.close_picker(),
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            let rows = self.menu_area.get();
            let outer = Rect::new(
                rows.x.saturating_sub(1),
                rows.y.saturating_sub(1),
                rows.width + 2,
                rows.height + 2,
            );
            // The item under the pointer, when it can act.
            let item = rows
                .contains(position)
                .then(|| menu_rows().get(usize::from(mouse.row - rows.y)).copied())
                .flatten()
                .flatten()
                .filter(|&index| {
                    self.menu_agent().is_some_and(|agent| {
                        menu_items(&agent.state, !agent.pane.is_empty(), !self.compact())[index].2
                    })
                });
            match (mouse.kind, item) {
                (MouseEventKind::Moved, Some(index)) => {
                    if let Some(menu) = &mut self.menu {
                        menu.selected = index;
                    }
                }
                (MouseEventKind::Down(MouseButton::Left), Some(index)) => {
                    return self.pick(MENU[index].0);
                }
                // Its border, a separator, or an item that cannot act.
                (MouseEventKind::Down(_), _) if outer.contains(position) => {}
                // Elsewhere a click closes it; a right-click on a window
                // goes on to open that window's menu.
                (MouseEventKind::Down(_), _) => self.menu = None,
                _ => {}
            }
            if self.menu.is_some() || mouse.kind != MouseEventKind::Down(MouseButton::Right) {
                return Outcome::Stay;
            }
        }
        let shown = self.shown.get();
        let on_board = !shown.compact
            && (shown.board.contains(position)
                || (self.canvas.dragging()
                    && matches!(mouse.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_))));
        if on_board {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.focus = Focus::Board;
            }
            if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
                match self.canvas.context(mouse.column, mouse.row) {
                    Some(Spot::Window) => self.open_menu(Some((mouse.column, mouse.row))),
                    Some(Spot::Header(project)) => self.open_picker(project),
                    None => {}
                }
                return Outcome::Stay;
            }
            match self.canvas.mouse(mouse) {
                Some(Gesture::Drop(moves)) => self.save_moves(moves),
                Some(Gesture::Open) => return self.act(Action::Confirm),
                None => {}
            }
            return Outcome::Stay;
        }
        if !shown.compact && !shown.list.contains(position) {
            return Outcome::Stay;
        }
        let count = self.entries().len();
        match mouse.kind {
            MouseEventKind::ScrollDown if count > 0 => {
                self.selected = (self.selected + 1).min(count - 1)
            }
            MouseEventKind::ScrollUp => self.selected = self.selected.saturating_sub(1),
            MouseEventKind::Down(MouseButton::Left) => {
                self.focus = Focus::List;
                let entry = self
                    .drawn
                    .borrow()
                    .iter()
                    .filter(|column| column.area.contains(position))
                    .find_map(|column| {
                        // Below the top border, counting the lines scrolled away.
                        let line =
                            column.scroll + usize::from(mouse.row.checked_sub(column.area.y + 1)?);
                        column
                            .places
                            .iter()
                            .find(|place| (place.line..place.line + place.lines).contains(&line))
                            .map(|place| place.entry)
                    });
                if let Some(entry) = entry {
                    self.selected = entry;
                }
            }
            _ => return Outcome::Stay,
        }
        self.follow_list();
        Outcome::Stay
    }

    /// Draws the overview; `typing` says the owner types into the selected
    /// window, and `status` is the chooser's latest outcome, an error when
    /// `true`.
    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        keys: &Keys,
        icons: &IconSet,
        typing: bool,
        status: Option<(&str, bool)>,
        compact: bool,
    ) {
        let area = frame.area();
        let inner = dialog::modal(frame, "Overview", area.width, area.height);
        let regions = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let body = regions[1];
        let panel = !compact && self.panel.unwrap_or(area.width >= PANEL_FROM);
        let (board, list) = if compact {
            (Rect::default(), body)
        } else if panel {
            let width = (body.width * 3 / 10).clamp(40, 60).min(body.width / 2);
            let split = Layout::horizontal([Constraint::Min(1), Constraint::Length(width)])
                .spacing(1)
                .split(body);
            (split[0], split[1])
        } else {
            (body, Rect::default())
        };
        self.shown.set(Shown {
            compact,
            board,
            list,
        });
        // The first drawing fits the board, before its zoom is shown.
        if !board.is_empty() {
            self.canvas.settle(board);
        }
        let listing = self.listing();
        let now = Utc::now();
        // What needs the owner and what runs, then the board's zoom.
        let mut top = self
            .overview
            .as_ref()
            .map(|overview| summary(overview, icons, now))
            .unwrap_or_default();
        if !compact && !self.canvas.windows().is_empty() {
            top.spans.push(Span::styled(
                format!("{:.0}%", self.canvas.zoom() * 100.0),
                Style::default().fg(MUTED),
            ));
        }
        frame.render_widget(Paragraph::new(top), regions[0]);
        self.terminal.set(Rect::default());
        self.panes.borrow_mut().clear();
        if !board.is_empty() {
            self.draw_board(frame, board, keys, icons, typing, !listing);
        } else {
            self.hints.borrow_mut().clear();
        }
        if list.is_empty() {
            self.drawn.borrow_mut().clear();
        } else {
            self.draw_list(frame, list, icons, now, listing);
        }
        if let Some(prompt) = &self.prompt {
            draw_prompt(
                frame,
                keys,
                if board.is_empty() { list } else { board },
                prompt,
            );
        }
        self.menu_area.set(Rect::default());
        if let (Some(menu), Some(agent)) = (&self.menu, self.menu_agent()) {
            // Beside its window, as the apps' ⋯ button sits on it.
            let window = self
                .canvas
                .selected()
                .filter(|window| !compact && window.process_key == agent.process_key)
                .and_then(|_| self.canvas.selected_area());
            let rows = draw_menu(
                frame,
                keys,
                menu,
                &agent,
                if board.is_empty() { list } else { board },
                window,
                !compact,
            );
            self.menu_area.set(rows);
        }
        self.picker_area.set(Rect::default());
        self.swatches.borrow_mut().clear();
        if let Some(picker) = &self.picker {
            let (area, swatches) = draw_picker(frame, keys, picker);
            self.picker_area.set(area);
            *self.swatches.borrow_mut() = swatches;
        }
        // A message replaces the hints, never mixes with them.
        let footer = regions[2];
        let message = status
            .map(|(text, bad)| (text.to_owned(), bad))
            .or_else(|| self.status.clone())
            .or_else(|| {
                self.jump.as_ref().map(|jump| {
                    (
                        format!(
                            "Jump: {}… · {} cancels",
                            jump.input,
                            keys.label(Action::Cancel)
                        ),
                        false,
                    )
                })
            })
            .or_else(|| {
                self.error
                    .as_ref()
                    .filter(|_| self.overview.is_some())
                    .map(|error| (format!("Not current: {error}"), true))
            });
        match message {
            Some((text, bad)) => {
                let tone = if bad {
                    dialog::Tone::Bad
                } else {
                    dialog::Tone::Info
                };
                frame.render_widget(dialog::status(&text, tone), footer);
            }
            None => {
                // The menu's first key is enough to find it.
                let hints: Vec<(String, &str)> = self
                    .hints(typing, listing)
                    .into_iter()
                    .map(|(action, label)| {
                        let key = match action {
                            Action::Actions => keys.first_label(action),
                            _ => keys.label(action),
                        };
                        (key, label)
                    })
                    .collect();
                frame.render_widget(Paragraph::new(dialog::hints(&hints)), footer)
            }
        }
        if self.tidy {
            dialog::confirm(
                frame,
                keys,
                "Tidy the board",
                &format!(
                    "Every window is laid out again: one frame per project, the Master's first, three windows to a row. {} puts them back.",
                    keys.label(Action::Undo)
                ),
                0,
            );
        }
        if self.help {
            draw_help(frame, keys);
        }
    }

    fn hints(&self, typing: bool, listing: bool) -> Vec<(Action, &'static str)> {
        let close = if self.standalone { "close" } else { "back" };
        if typing {
            return vec![(Action::PreviewEnter, "return")];
        }
        if self.prompt.is_some() {
            return vec![
                (Action::Confirm, "send"),
                (Action::ClearInput, "clear"),
                (Action::Cancel, "cancel"),
            ];
        }
        if let Some(frame) = self.canvas.moving() {
            return vec![
                (Action::Down, if frame { "move frame" } else { "move" }),
                (Action::PanDown, "move more"),
                (Action::Confirm, "drop"),
                (Action::Cancel, "put back"),
            ];
        }
        if self.picker.is_some() {
            return vec![
                (Action::Expand, "move"),
                (Action::Confirm, "apply"),
                (Action::Cancel, "cancel"),
            ];
        }
        if self.menu.is_some() {
            return vec![
                (Action::Down, "move"),
                (Action::Confirm, "choose"),
                (Action::Cancel, "close"),
            ];
        }
        let mut hints = vec![(Action::Confirm, "open")];
        match self.target() {
            Some(Entry::Agent { exited: true, .. }) => hints.push((Action::Close, "delete")),
            Some(Entry::ProjectFile(_)) => hints[0].1 = "info",
            Some(Entry::Ended(_)) => {
                hints[0].1 = "restore";
                hints.extend([(Action::Actions, "actions"), (Action::Close, "delete")]);
            }
            Some(Entry::Agent { exited: false, .. }) => {
                hints.push((Action::Actions, "actions"));
                hints.push((Action::Prompt, "message"));
                if !self.compact() {
                    hints.push((Action::PreviewEnter, "type"));
                }
                hints.extend([
                    (Action::Mute, "mute"),
                    (Action::Stop, "stop"),
                    (Action::Close, "close"),
                ]);
            }
            _ => {}
        }
        if listing {
            hints.extend([(Action::Down, "move"), (Action::NextProject, "section")]);
            if !self.compact() {
                hints.push((Action::FocusHistory, "board"));
            }
        } else {
            hints.extend([
                (Action::MoveWindow, "move"),
                (Action::ZoomFit, "fit"),
                (Action::ZoomIn, "zoom"),
                (Action::Exited, "ended"),
            ]);
            if !self.shown.get().list.is_empty() {
                hints.push((Action::FocusHistory, "panel"));
            }
            hints.push((Action::Panel, "side panel"));
        }
        hints.extend([(Action::Help, "keys"), (Action::Cancel, close)]);
        hints
    }

    fn draw_board(
        &self,
        frame: &mut Frame,
        area: Rect,
        keys: &Keys,
        icons: &IconSet,
        typing: bool,
        focused: bool,
    ) {
        self.hints.borrow_mut().clear();
        if self.canvas.windows().is_empty() {
            let (text, tone) = match &self.canvas_error {
                Some(error) => (
                    format!("The canvas is unavailable: {error}"),
                    dialog::Tone::Bad,
                ),
                None if !self.read => ("Reading the canvas…".to_owned(), dialog::Tone::Info),
                None => ("No agents are running.".to_owned(), dialog::Tone::Info),
            };
            frame.render_widget(dialog::status(&text, tone), area);
            return;
        }
        let shots = self
            .captures
            .shots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let hints = self.board_hints(keys, typing);
        let typed = self.jump.as_ref().map_or("", |jump| jump.input.as_str());
        let shown: HashMap<String, String> = hints
            .iter()
            .filter(|(_, hint)| hint.starts_with(typed))
            .cloned()
            .collect();
        *self.hints.borrow_mut() = hints;
        let ctx = canvas_ui::Ctx {
            icons,
            shots: &shots,
            focused,
            typing,
            hints: &shown,
            teams: &self.teams,
        };
        let drawn = self.canvas.draw(frame.buffer_mut(), area, &ctx);
        self.terminal.set(drawn.terminal);
        *self.panes.borrow_mut() = drawn.panes;
        if let Some(error) = &self.canvas_error {
            let line = Rect { height: 1, ..area };
            frame.render_widget(Clear, line);
            frame.render_widget(
                dialog::status(&format!("Not current: {error}"), dialog::Tone::Bad),
                line,
            );
        }
    }

    fn draw_list(
        &self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        now: DateTime<Utc>,
        focused: bool,
    ) {
        let Some(overview) = &self.overview else {
            let (text, tone) = match &self.error {
                Some(error) => (
                    format!("The overview is unavailable: {error}"),
                    dialog::Tone::Bad,
                ),
                None => ("Reading the overview…".to_owned(), dialog::Tone::Info),
            };
            frame.render_widget(dialog::status(&text, tone), area);
            return;
        };
        let width = usize::from(area.width.saturating_sub(4));
        let (mut lines, mut places) = (Vec::new(), Vec::new());
        let mut index = 0;
        // The selected agent's row says more on a compact terminal.
        let expand = self.compact().then_some(self.selected);
        let agents = |keys: &[&str],
                      index: &mut usize,
                      lines: &mut Vec<Line<'static>>,
                      places: &mut Vec<Place>| {
            for key in keys {
                let (title, nothing) = match *key {
                    "attention" => ("Needs you", "Nothing needs you"),
                    "running" => ("Working", "No agent is working"),
                    "ready" => ("Ready", "No agent is waiting for a prompt"),
                    _ => ("Recently ended", "No conversation ended in the last day"),
                };
                agent_section(
                    overview,
                    key,
                    (title, nothing),
                    icons,
                    &self.teams,
                    width,
                    now,
                    expand,
                    index,
                    lines,
                    places,
                );
            }
        };
        let (attention, rest) = self.live_sections().split_at(1);
        agents(attention, &mut index, &mut lines, &mut places);
        file_section(overview, icons, width, &mut index, &mut lines, &mut places);
        agents(rest, &mut index, &mut lines, &mut places);
        plan_sections(
            overview,
            icons,
            width,
            now,
            &mut index,
            &mut lines,
            &mut places,
        );
        agents(&["ended"], &mut index, &mut lines, &mut places);
        let selected = focused.then_some(self.selected);
        *self.drawn.borrow_mut() = vec![column(frame, area, lines, places, selected)];
    }
}

/// Sends `text` to the live agent running as `process`: refused before
/// anything reaches it, `true` keeping the message, or uncertain.
fn deliver(
    worker: &Worker,
    process: &str,
    pid: u32,
    title: &str,
    text: &str,
) -> Result<String, (String, bool)> {
    let listed = worker
        .call("list_agents", json!({}))
        .map_err(|error| (format!("Nothing was sent: {error}"), true))?;
    let id = list(&listed["agents"])
        .iter()
        .find(|agent| agent["process_key"] == process && agent["pid"] == pid)
        .and_then(|agent| agent["id"].as_str())
        .ok_or_else(|| (format!("{title} is gone; nothing was sent."), true))?
        .to_owned();
    match worker.call("send_message", json!({"id": id, "text": text})) {
        Ok(reply) if reply["submitted"] == true => Ok(format!("Sent to {title}.")),
        Ok(reply) => {
            let reason = serde_json::from_value::<muxscope_protocol::InputBlockReason>(
                reply["reason"].clone(),
            )
            .unwrap_or(muxscope_protocol::InputBlockReason::Unavailable);
            Err((format!("Not sent: {}", reason.message()), true))
        }
        Err(error) => Err((
            format!(
                "The worker did not confirm the message, so it may have arrived; it was not sent again: {error}"
            ),
            false,
        )),
    }
}

/// Ends the running turn of the live agent running as `process` through the
/// worker's `interrupt_agent`, as Escape does in its terminal. The worker's
/// state is checked first, so an idle agent, a question, or an approval gets
/// nothing; a refusal sent nothing, and an unconfirmed interrupt is never
/// sent again.
fn interrupt(worker: &Worker, process: &str, pid: u32, title: &str) -> Result<String, String> {
    use muxscope_protocol::InputBlockReason;
    let refused = |reason: InputBlockReason| format!("Not interrupted: {}", reason.message());
    let listed = worker
        .call("list_agents", json!({}))
        .map_err(|error| format!("Nothing was sent: {error}"))?;
    let agent = list(&listed["agents"])
        .iter()
        .find(|agent| agent["process_key"] == process && agent["pid"] == pid)
        .ok_or_else(|| format!("{title} is gone; nothing was sent."))?;
    match text(&agent["state"]) {
        _ if agent["question_pending"] == true => {
            return Err(refused(InputBlockReason::QuestionPending));
        }
        "running" => {}
        "approval" => return Err(refused(InputBlockReason::Approval)),
        "input" => return Err(refused(InputBlockReason::QuestionPending)),
        _ => return Err(refused(InputBlockReason::NotRunning)),
    }
    let id = text(&agent["id"]);
    match worker.call("interrupt_agent", json!({"id": id})) {
        Ok(reply) if reply["id"] == id && reply["interrupt_sent"] == true => {
            Ok(format!("Interrupted {title}."))
        }
        Ok(reply) if reply["id"] == id && reply["rejected"] == true => Err(refused(
            serde_json::from_value(reply["reason"].clone())
                .unwrap_or(InputBlockReason::Unavailable),
        )),
        Ok(_) => Err(format!(
            "The worker's reply did not say whether {title} was interrupted; it was not sent again."
        )),
        Err(error) => Err(format!(
            "The worker did not confirm the interrupt, so it may have arrived; it was not sent again: {error}"
        )),
    }
}

/// What `canvas`, `canvas_move`, and `canvas_tidy` take besides their own:
/// whether the board shows every recently ended agent.
fn board_params(ended: bool) -> Value {
    if ended {
        json!({"exited": true})
    } else {
        json!({})
    }
}

/// Rereads the board and the overview at once, then on each change event,
/// at most once a second, at once after the owner's own change, and every
/// 10 seconds for the clock-driven parts.
fn watch(
    socket: &Path,
    sender: &mpsc::SyncSender<Read>,
    refresh: &mpsc::Receiver<()>,
    stop: &AtomicBool,
    ended: &AtomicBool,
    wake: Option<&mpsc::SyncSender<()>>,
) {
    use muxscope_protocol::Topic;
    let mut watcher: Option<crate::server::Server> = None;
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let mut failure = None;
        if watcher.as_ref().is_none_or(crate::server::Server::closed) {
            match crate::server::watch(
                socket,
                &[
                    Topic::Agents,
                    Topic::History,
                    Topic::Tasks,
                    Topic::Canvas,
                    Topic::Resync,
                ],
            ) {
                Ok(connection) => watcher = Some(connection),
                Err(error) => {
                    watcher = None;
                    failure = Some(format!("{error:#}"));
                }
            }
        }
        let read = match (&watcher, failure) {
            (Some(connection), None) => {
                let call = |method: &str, params: Value| {
                    connection
                        .call(method, params)
                        .map_err(|error| format!("{error:#}"))
                };
                Read {
                    canvas: call("canvas", board_params(ended.load(Ordering::Acquire))),
                    overview: call("overview", json!({})),
                    teams: roster(&call),
                }
            }
            (_, failure) => {
                let error = failure.unwrap_or_else(|| "No worker connection".into());
                Read {
                    canvas: Err(error.clone()),
                    overview: Err(error),
                    teams: None,
                }
            }
        };
        let failed = read.canvas.is_err() || read.overview.is_err();
        if watcher.as_ref().is_some_and(crate::server::Server::closed) {
            watcher = None;
        }
        if sender.send(read).is_err() {
            return;
        }
        if let Some(wake) = wake {
            let _ = wake.try_send(());
        }
        let deadline = started + Duration::from_secs(if failed { 2 } else { 10 });
        let mut changed = false;
        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
            if refresh.try_recv().is_ok() {
                break;
            }
            let Some(connection) = watcher.as_ref() else {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            };
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(_)) => changed = true,
                Ok(None) => {}
                Err(_) => {
                    watcher = None;
                    break;
                }
            }
            if changed && started.elapsed() >= Duration::from_secs(1) {
                break;
            }
        }
    }
}

/// Who manages whom, from the worker's agents and then its history, so a
/// live agent's name is the one the tags use.
fn roster(call: &dyn Fn(&str, Value) -> Result<Value, String>) -> Option<team::Roster> {
    let agents = call("list_agents", json!({})).ok()?;
    let history = call("list_history", json!({"limit": 2000})).ok()?;
    Some(team::Roster::listed(
        list(&agents["agents"])
            .iter()
            .chain(list(&history["entries"])),
    ))
}

/// Captures the wanted panes' screens, all of them each round, a round per
/// interval.
fn capture(
    hosts: &crate::host::Hosts,
    wanted: &Mutex<Wanted>,
    shots: &Mutex<HashMap<String, Result<Preview, String>>>,
    stop: &AtomicBool,
    wake: Option<&mpsc::SyncSender<()>>,
) {
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let (panes, interval) = wanted
            .lock()
            .map(|wanted| wanted.clone())
            .unwrap_or_default();
        if panes.is_empty() {
            if let Ok(mut shots) = shots.lock() {
                shots.clear();
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let mut fresh = HashMap::new();
        for (pane, location) in &panes {
            let shot = crate::preview::capture(hosts, location).map_err(|error| error.to_string());
            fresh.insert(pane.clone(), shot);
        }
        if let Ok(mut shots) = shots.lock() {
            *shots = fresh;
        }
        if let Some(wake) = wake {
            let _ = wake.try_send(());
        }
        let deadline = started + interval.max(Duration::from_millis(10));
        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(25)),
            );
        }
    }
}

/// The message box at the bottom of `area`.
fn draw_prompt(frame: &mut Frame, keys: &Keys, area: Rect, prompt: &Prompt) {
    if area.height < 3 {
        return;
    }
    let rect = Rect {
        y: area.bottom() - 3,
        height: 3,
        ..area
    };
    frame.render_widget(Clear, rect);
    let sending = prompt.sending.is_some();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BLUE))
        .title(Span::styled(
            format!(
                " Message {} ",
                dialog::head(
                    &dialog::one_line(&prompt.title),
                    usize::from(rect.width.saturating_sub(14))
                )
            ),
            Style::default().fg(BLUE).bold(),
        ))
        .title_bottom(
            Line::from(Span::styled(
                if sending {
                    " Sending… ".to_owned()
                } else {
                    format!(
                        " {} send · {} cancel ",
                        keys.typing_label(Action::Confirm),
                        keys.typing_label(Action::Cancel)
                    )
                },
                Style::default().fg(MUTED),
            ))
            .right_aligned(),
        )
        .style(Style::default().bg(dialog::BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let room = usize::from(inner.width.saturating_sub(2));
    let shown = dialog::tail(&prompt.text, room);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(shown.to_owned(), Style::default().fg(FG)),
            Span::styled(if sending { "" } else { "█" }, Style::default().fg(BLUE)),
        ])),
        inner,
    );
}

/// A window's actions menu in the dialogs' look: the agent's name over its
/// items, each with its configured key, those that cannot act dimmed. It
/// opens at a right-click, else under its window's top-right corner, else
/// in the middle of `bounds`, and always on screen. Returns where its rows
/// are.
fn draw_menu(
    frame: &mut Frame,
    keys: &Keys,
    menu: &Menu,
    agent: &Chosen,
    bounds: Rect,
    window: Option<Rect>,
    board: bool,
) -> Rect {
    let items = menu_items(&agent.state, !agent.pane.is_empty(), board);
    let shortcuts: Vec<String> = items
        .iter()
        .map(|(action, _, _)| keys.label(*action))
        .collect();
    let label_width = items
        .iter()
        .map(|(_, label, _)| dialog::width(label))
        .max()
        .unwrap_or_default();
    let key_width = shortcuts
        .iter()
        .map(|key| dialog::width(key))
        .max()
        .unwrap_or_default();
    let screen = frame.area();
    // A border, the marker, a label, a gap, a key, and a margin.
    let fitted = label_width + key_width + 7;
    let width = (fitted.max((dialog::width(&agent.title) + 6).min(48)) as u16).min(screen.width);
    let rows = menu_rows();
    let height = (rows.len() as u16 + 2).min(screen.height);
    let bounds = if bounds.width >= width && bounds.height >= height {
        bounds
    } else {
        screen
    };
    let (x, y) = match (menu.at, window) {
        // Right of and below the pointer, or flipped to fit.
        (Some((column, row)), _) => (
            if column + width <= bounds.right() {
                column
            } else {
                (column + 1).saturating_sub(width)
            },
            if row + height <= bounds.bottom() {
                row
            } else {
                (row + 1).saturating_sub(height)
            },
        ),
        (None, Some(window)) => (window.right().saturating_sub(width), window.y + 1),
        (None, None) => (
            bounds.x + bounds.width.saturating_sub(width) / 2,
            bounds.y + bounds.height.saturating_sub(height) / 2,
        ),
    };
    let rect = Rect::new(
        x.min(bounds.right().saturating_sub(width)).max(bounds.x),
        y.min(bounds.bottom().saturating_sub(height)).max(bounds.y),
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let title = dialog::head(
        &dialog::one_line(&agent.title),
        usize::from(width.saturating_sub(4)),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BLUE))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(BLUE).bold(),
        ))
        .style(Style::default().bg(dialog::BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let lines: Vec<Line> = rows
        .iter()
        .map(|row| {
            let Some(index) = *row else {
                return Line::styled(
                    "─".repeat(usize::from(inner.width)),
                    Style::default().fg(SURFACE),
                );
            };
            let (action, label, enabled) = items[index];
            let key = &shortcuts[index];
            let color = if !enabled {
                MUTED
            } else if matches!(action, Action::Stop | Action::Close) {
                RED
            } else {
                FG
            };
            let gap = usize::from(inner.width)
                .saturating_sub(dialog::width(label) + dialog::width(key) + 2)
                .max(1);
            let active = index == menu.selected;
            let line = Line::from(vec![
                Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                Span::styled(label, Style::default().fg(color)),
                Span::raw(" ".repeat(gap)),
                Span::styled(
                    key.clone(),
                    if enabled {
                        Style::default().fg(BLUE).bold()
                    } else {
                        Style::default().fg(MUTED)
                    },
                ),
                Span::raw(" "),
            ]);
            if active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    inner
}

/// A project's color picker in the dialogs' look, its border in the chosen
/// color: the 12 colors as swatches, two rows of six in hue order, the
/// chosen one boxed and the project's color now marked ●. Returns where the
/// picker is and where each swatch is.
fn draw_picker(frame: &mut Frame, keys: &Keys, picker: &Picker) -> (Rect, Vec<(Rect, u8)>) {
    let screen = frame.area();
    // Narrower swatches on a phone.
    let block: u16 = if screen.width >= 46 { 5 } else { 3 };
    let cell = block + 2;
    let grid = cell * u16::from(SWATCH_ROW);
    let title = format!(
        "Color of {}",
        dialog::head(&dialog::one_line(&picker.project), 40)
    );
    let width = (grid + 4)
        .max(dialog::width(&title) as u16 + 6)
        .min(screen.width);
    // A blank row, two rows of swatches, a blank row, and the hints.
    let height = 11.min(screen.height);
    let outer = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let inner = dialog::modal_colored(
        frame,
        &title,
        width,
        height,
        canvas_ui::project_color(picker.selected),
    );
    let (x0, y0) = (inner.x + inner.width.saturating_sub(grid) / 2, inner.y + 1);
    let mut swatches = Vec::new();
    for color in 0..12 {
        let (row, column) = (color / SWATCH_ROW, color % SWATCH_ROW);
        let area = Rect::new(
            x0 + u16::from(column) * cell,
            y0 + u16::from(row) * 3,
            cell,
            3,
        )
        .intersection(inner);
        if area.is_empty() {
            continue;
        }
        swatches.push((area, color));
        if color == picker.selected {
            frame.render_widget(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(FG).bold()),
                area,
            );
        }
        let shade = canvas_ui::project_color(color);
        let buffer = frame.buffer_mut();
        for offset in 0..block {
            let place = Position::new(area.x + 1 + offset, area.y + 1);
            if !inner.contains(place) {
                continue;
            }
            let cell = &mut buffer[(place.x, place.y)];
            if color == picker.current && offset == block / 2 {
                cell.set_symbol("●").set_fg(dialog::BG).set_bg(shade);
            } else {
                cell.set_symbol("█").set_fg(shade);
            }
        }
    }
    if inner.height > 1 {
        let hints = Rect {
            y: inner.bottom() - 1,
            height: 1,
            ..inner
        };
        frame.render_widget(
            Paragraph::new(dialog::hints(&[
                (arrows(keys), "choose"),
                (keys.label(Action::Confirm), "apply"),
                (keys.label(Action::Cancel), "cancel"),
            ])),
            hints,
        );
    }
    (outer, swatches)
}

/// The keys that move between colors, as arrows when they are.
fn arrows(keys: &Keys) -> String {
    let labels = [Action::Collapse, Action::Expand, Action::Up, Action::Down]
        .map(|action| keys.first_label(action));
    let glyphs: Vec<&str> = labels
        .iter()
        .map(|label| match label.as_str() {
            "Left" => "←",
            "Right" => "→",
            "Up" => "↑",
            "Down" => "↓",
            _ => "",
        })
        .collect();
    if glyphs.iter().all(|glyph| !glyph.is_empty()) {
        glyphs.concat()
    } else {
        labels
            .iter()
            .filter(|label| !label.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// The overview's keys, from the configuration.
fn draw_help(frame: &mut Frame, keys: &Keys) {
    let mut rows: Vec<(String, &str)> = vec![
        (
            [Action::Up, Action::Down, Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "Select the nearest window that way; move through the list",
        ),
        (
            keys.label(Action::NextProject),
            "Next frame, or list section",
        ),
        (
            "0-9, a-z".to_owned(),
            "Type the hint on a window to select it, leaving the view; Enter opens it",
        ),
        (
            keys.label(Action::Confirm),
            "Open the selected agent's pane, restore an ended one, open a note's schedule, or the list's entry",
        ),
        (
            keys.label(Action::PreviewEnter),
            "Type into the selected window's terminal; again to return",
        ),
        (
            keys.label(Action::Stop),
            "Stop the selected agent; its conversation stays restorable",
        ),
        (
            keys.label(Action::Close),
            "Close its terminal; delete an ended conversation",
        ),
        (keys.label(Action::Rename), "Rename the selected agent"),
        (keys.label(Action::Schedule), "Schedule it"),
        (
            keys.label(Action::FocusHistory),
            "Switch between the board and the side panel",
        ),
        (
            keys.label(Action::Exited),
            "Show every recently ended agent, or only those that started live ones; remembered",
        ),
    ];
    for (title, actions) in keys.sections() {
        if title == "Overview" {
            rows.extend(actions);
        }
    }
    rows.extend([
        (keys.label(Action::Help), "Keys / return"),
        (keys.label(Action::Cancel), "Leave the overview"),
    ]);
    let width = rows
        .iter()
        .map(|(key, _)| dialog::width(key))
        .max()
        .unwrap_or_default();
    let mut lines: Vec<Line> = rows
        .into_iter()
        .map(|(key, description)| {
            Line::from(vec![
                Span::styled(format!("{key:>width$}  "), Style::default().fg(BLUE).bold()),
                Span::styled(description.to_owned(), Style::default().fg(FG)),
            ])
        })
        .collect();
    lines.push(Line::default());
    lines.push(Line::styled(
        "Mouse: click selects, and opens a note's schedule; right-click a window for its actions, a frame's header for its color; drag a title to move its window, a frame's header to move the frame, or the board to pan; the wheel pans, with Ctrl it zooms; click the minimap to look there.",
        Style::default().fg(MUTED),
    ));
    let screen = frame.area();
    let inner = dialog::modal(
        frame,
        "Overview keys",
        dialog::width_for(screen.width, 110),
        (lines.len() as u16 + 5).min(screen.height),
    );
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// A key's character when it is typed plainly, without Ctrl or Alt.
fn plain(key: KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(letter)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(letter)
        }
        _ => None,
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// An agent's PID, or a machine agent's handle, as the tree lists it.
fn agent_pid(agent: &Value) -> u32 {
    if agent["machine"].is_object() {
        crate::machines_ui::handle(text(&agent["process_key"]))
    } else {
        agent["pid"].as_u64().unwrap_or_default() as u32
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub(crate) fn state(name: &str) -> Option<State> {
    Some(match name {
        "running" => State::Running,
        "question" => State::Input,
        "approval" => State::Approval,
        "idle" => State::Idle,
        "unknown" | "starting" => State::Unknown,
        _ => return None,
    })
}

pub(crate) fn color(state: Option<State>) -> Color {
    match state {
        Some(State::Running) => GREEN,
        Some(State::Input) => YELLOW,
        Some(State::Approval) => RED,
        Some(State::Idle) => BLUE,
        _ => MUTED,
    }
}

/// How long ago, briefly.
fn ago(ms: i64, now: DateTime<Utc>) -> String {
    // An agent without a recorded change has no age to show.
    if ms <= 0 {
        return String::new();
    }
    let seconds = (now.timestamp_millis() - ms).max(0) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// A local time: the hour today, else its day too, and how soon.
fn when(ms: i64, now: DateTime<Utc>) -> String {
    let Some(at) = DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    let local = at.with_timezone(&Local);
    let today = now.with_timezone(&Local).date_naive();
    // A weekday names a day only within the coming week.
    let day = match (local.date_naive() - today).num_days() {
        0 => String::new(),
        1 => "tomorrow ".into(),
        2..=6 => local.format("%a ").to_string(),
        _ if local.year() == today.year() => local.format("%a %-d %b ").to_string(),
        _ => local.format("%-d %b %Y ").to_string(),
    };
    let minutes = (ms - now.timestamp_millis()).max(0) / 60_000;
    let soon = match minutes {
        0 => " (now)".into(),
        1..60 => format!(" (in {minutes}m)"),
        60..1440 => format!(" (in {}h)", minutes / 60),
        _ => String::new(),
    };
    format!("{day}{}{soon}", local.format("%H:%M"))
}

fn summary(overview: &Value, icons: &IconSet, now: DateTime<Utc>) -> Line<'static> {
    let count = |key: &str| list(&overview[key]).len();
    let mut spans = Vec::new();
    for (key, state, label) in [
        ("attention", State::Input, "need you"),
        ("running", State::Running, "running"),
        ("ready", State::Idle, "ready"),
    ] {
        let style = if count(key) > 0 {
            Style::default().fg(color(Some(state))).bold()
        } else {
            Style::default().fg(MUTED)
        };
        spans.push(Span::styled(
            format!("{} {} {label}", icons.state(state), count(key)),
            style,
        ));
        spans.push(Span::raw("   "));
    }
    let schedules = &overview["schedules"];
    if let Some(next) = list(&schedules["next"]).first() {
        spans.push(Span::styled(
            format!(
                "next run {}",
                when(next["next_ms"].as_i64().unwrap_or_default(), now)
            ),
            Style::default().fg(FG),
        ));
        spans.push(Span::raw("   "));
    }
    let tasks = list(&overview["tasks"]["items"]);
    if overview["tasks"]["available"] == true {
        let late = tasks.iter().filter(|task| task["overdue"] == true).count();
        let style = if late > 0 {
            Style::default().fg(RED).bold()
        } else {
            Style::default().fg(FG)
        };
        spans.push(Span::styled(
            format!(
                "{} {} today{}",
                icons.get(Icon::Task),
                tasks.len(),
                if late > 0 {
                    format!(", {late} overdue")
                } else {
                    String::new()
                }
            ),
            style,
        ));
        spans.push(Span::raw("   "));
    }
    Line::from(spans)
}

/// A row's project, at most a third of it so the title keeps its room.
fn side(text: &str, width: usize) -> String {
    dialog::head(text, (width / 3).max(6))
}

fn heading(title: &str, count: Option<usize>) -> Line<'static> {
    let mut spans = vec![Span::styled(
        title.to_owned(),
        Style::default().fg(FG).bold(),
    )];
    if let Some(count) = count.filter(|count| *count > 0) {
        spans.push(Span::styled(
            format!(" {count}"),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

fn empty(text: &str) -> Line<'static> {
    Line::styled(format!("  {text}"), Style::default().fg(MUTED))
}

/// One entry: an icon, the text, and a right-aligned detail in `width` columns.
fn entry(
    icon: Span<'static>,
    title: &str,
    tags: &team::Tags,
    detail: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    let detail_width: usize = detail.iter().map(|span| dialog::width(&span.content)).sum();
    let room = width.saturating_sub(dialog::width(&icon.content) + detail_width + 2);
    let fitted = team::fit(
        &crate::dialog::one_line(title),
        tags.manager,
        "",
        tags.member.as_deref(),
        room,
    );
    let gap = width.saturating_sub(dialog::width(&icon.content) + fitted.width() + detail_width);
    let mut spans = vec![icon];
    spans.extend(tag_spans(fitted, Style::default().fg(FG)));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(detail);
    Line::from(spans)
}

/// A fitted name with its team's tags, the name in `style`.
pub(crate) fn tag_spans(fitted: team::Fitted, style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if !fitted.manager.is_empty() {
        spans.push(Span::styled(
            fitted.manager,
            Style::default().fg(crate::ui::MANAGER).bold(),
        ));
    }
    spans.push(Span::styled(fitted.name, style));
    if !fitted.member.is_empty() {
        spans.push(Span::styled(
            fitted.member,
            Style::default().fg(crate::ui::MEMBER),
        ));
    }
    spans
}

/// Where an entry is drawn in its column: its first line and how many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    line: usize,
    lines: usize,
    entry: usize,
}

/// An agent section's lines under its title, or what it says when empty,
/// with each entry's place; the `expand` entry shows all its newest
/// messages, the others their last.
#[allow(clippy::too_many_arguments)]
fn agent_section(
    overview: &Value,
    key: &str,
    (title, nothing): (&str, &str),
    icons: &IconSet,
    teams: &team::Roster,
    width: usize,
    now: DateTime<Utc>,
    expand: Option<usize>,
    index: &mut usize,
    lines: &mut Vec<Line<'static>>,
    places: &mut Vec<Place>,
) {
    let agents = list(&overview[key]);
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(heading(title, Some(agents.len())));
    if agents.is_empty() {
        lines.push(empty(nothing));
    }
    for agent in agents {
        let start = lines.len();
        let state = state(text(&agent["state"]));
        let icon = match state {
            Some(state) => icons.state(state),
            None => "·",
        };
        let provider = Provider::parse(text(&agent["provider"]));
        let (badge, badge_color) = icons.provider(provider);
        let detail = vec![
            Span::styled(
                format!("{} ", side(text(&agent["project"]), width)),
                Style::default().fg(MUTED),
            ),
            Span::styled(format!("{badge} "), badge_color),
            Span::styled(
                if agent["muted"] == true {
                    format!("{} ", icons.get(Icon::Muted))
                } else {
                    String::new()
                },
                Style::default().fg(MUTED),
            ),
            Span::styled(
                format!(
                    "{:>3}",
                    ago(agent["updated_ms"].as_i64().unwrap_or_default(), now)
                ),
                Style::default().fg(MUTED),
            ),
        ];
        let title = match text(&agent["title"]) {
            "" => dialog::provider_name(provider.unwrap_or(Provider::Codex)),
            title => title,
        };
        // The overview lists every agent on its own, never beneath its manager.
        lines.push(entry(
            Span::styled(format!("{icon} "), color(state)),
            title,
            &teams.tags(text(&agent["conversation_key"])),
            detail,
            width,
        ));
        let note = text(&agent["detail"]);
        if matches!(key, "attention" | "running") && !note.is_empty() && note != title {
            lines.push(Line::styled(
                format!(
                    "  {}",
                    dialog::head(&dialog::one_line(note), width.saturating_sub(2))
                ),
                Style::default().fg(MUTED),
            ));
        }
        // What it last said, or the prompt it works on.
        let peek = list(&agent["peek"]);
        let shown = if expand == Some(*index) {
            peek
        } else {
            &peek[peek.len().saturating_sub(1)..]
        };
        for message in shown {
            let mark = if message["owner"] == true { "› " } else { "" };
            // A shared conversation's prompt names its sender.
            let said = match crate::machines_ui::sender(
                text(&agent["process_key"]),
                text(&message["text"]),
            ) {
                Some((name, rest)) if message["owner"] == true => format!("{name}: {rest}"),
                _ => text(&message["text"]).to_owned(),
            };
            lines.push(Line::styled(
                format!(
                    "  {mark}{}",
                    dialog::head(
                        &dialog::one_line(&said),
                        width.saturating_sub(2 + mark.chars().count())
                    )
                ),
                Style::default().fg(MUTED).italic(),
            ));
        }
        places.push(Place {
            line: start,
            lines: lines.len() - start,
            entry: *index,
        });
        *index += 1;
    }
}

/// The schedule and task sections' lines, one line per entry.
/// The project files that need the owner, under the agents that do; nothing
/// when none does.
fn file_section(
    overview: &Value,
    icons: &IconSet,
    width: usize,
    index: &mut usize,
    lines: &mut Vec<Line<'static>>,
    places: &mut Vec<Place>,
) {
    let files = list(&overview["project_files"]);
    if files.is_empty() {
        return;
    }
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(heading("Project files", Some(files.len())));
    for file in files {
        places.push(Place {
            line: lines.len(),
            lines: 1,
            entry: *index,
        });
        *index += 1;
        let pending = list(&file["pending"]).len();
        let (icon, tone, state) = if !file["error"].is_null() {
            (Icon::Invalid, RED, "invalid".to_owned())
        } else {
            match text(&file["state"]) {
                "untrusted" => (Icon::Untrusted, YELLOW, "waiting for trust".to_owned()),
                "missing" => (Icon::Missing, YELLOW, "missing".to_owned()),
                _ => (
                    Icon::Awaiting,
                    YELLOW,
                    format!("{pending} awaiting approval"),
                ),
            }
        };
        lines.push(entry(
            Span::styled(format!("{} ", icons.get(icon)), tone),
            &format!("{} · muxscope.toml", text(&file["project"])),
            &team::Tags::default(),
            vec![Span::styled(format!(" {state}"), tone)],
            width,
        ));
    }
}

fn plan_sections(
    overview: &Value,
    icons: &IconSet,
    width: usize,
    now: DateTime<Utc>,
    index: &mut usize,
    lines: &mut Vec<Line<'static>>,
    places: &mut Vec<Place>,
) {
    let mut mark = |lines: &Vec<Line<'static>>, index: &mut usize| {
        places.push(Place {
            line: lines.len(),
            lines: 1,
            entry: *index,
        });
        *index += 1;
    };
    let schedules = &overview["schedules"];
    let next = list(&schedules["next"]);
    let problems = list(&schedules["problems"]);
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(heading("Coming up", None));
    if schedules["available"] != true {
        lines.push(empty("Schedules are unavailable"));
    } else if schedules["worker_running"] != true {
        lines.push(Line::styled(
            "  The schedule worker is stopped",
            Style::default().fg(YELLOW),
        ));
    }
    // Paused schedules never run, so they are counted, not listed.
    let paused = schedules["paused"].as_u64().unwrap_or_default();
    if schedules["available"] == true && next.is_empty() && problems.is_empty() {
        lines.push(empty(&match paused {
            0 => "Nothing scheduled".to_owned(),
            _ => format!("Nothing scheduled to run; {paused} paused"),
        }));
    }
    for schedule in next {
        mark(lines, index);
        let provider = Provider::parse(text(&schedule["provider"]));
        let (badge, badge_color) = icons.provider(provider);
        lines.push(entry(
            Span::styled(
                format!(
                    "{} ",
                    when(schedule["next_ms"].as_i64().unwrap_or_default(), now)
                ),
                Style::default().fg(BLUE),
            ),
            text(&schedule["prompt"]),
            &team::Tags::default(),
            vec![
                Span::styled(
                    format!(" {} ", side(text(&schedule["project"]), width)),
                    Style::default().fg(MUTED),
                ),
                Span::styled(badge.to_owned(), badge_color),
            ],
            width,
        ));
    }
    for problem in problems {
        mark(lines, index);
        let (label, tone) = match text(&problem["status"]) {
            "recovery" => ("needs recovery", RED),
            "uncertain" => ("uncertain", YELLOW),
            _ => ("failed", RED),
        };
        lines.push(entry(
            Span::styled(format!("{} {label} ", icons.get(Icon::Approval)), tone),
            &format!("{}: {}", text(&problem["id"]), text(&problem["prompt"])),
            &team::Tags::default(),
            vec![Span::styled(
                format!(" {}", side(text(&problem["project"]), width)),
                Style::default().fg(MUTED),
            )],
            width,
        ));
    }
    if paused > 0 && !(next.is_empty() && problems.is_empty()) {
        lines.push(empty(&format!("{paused} paused")));
    }
    let tasks = &overview["tasks"];
    lines.push(Line::default());
    lines.push(heading("Today", Some(list(&tasks["items"]).len())));
    if tasks["available"] != true {
        lines.push(empty(&match text(&tasks["message"]) {
            "" => "Personal tasks are off".to_owned(),
            reason => format!("Personal tasks are unavailable: {reason}"),
        }));
    } else if list(&tasks["items"]).is_empty() {
        lines.push(empty("Nothing due today"));
    }
    for task in list(&tasks["items"]) {
        mark(lines, index);
        let due = task["due_ms"].as_i64();
        // A start that has passed carries on today, as the task list says.
        let started = due
            .and_then(DateTime::from_timestamp_millis)
            .map(|at| at.with_timezone(&Local).date_naive())
            .filter(|day| {
                task["deadline"] != true && *day < now.with_timezone(&Local).date_naive()
            });
        let label = if task["overdue"] == true {
            Span::styled("overdue", Style::default().fg(RED).bold())
        } else if let Some(day) = started {
            Span::styled(
                day.format("since %-d %b").to_string(),
                Style::default().fg(MUTED),
            )
        } else if task["all_day"] == true || due.is_none() {
            Span::styled("today", Style::default().fg(MUTED))
        } else {
            let at = due
                .and_then(DateTime::from_timestamp_millis)
                .map(|at| at.with_timezone(&Local).format("%H:%M").to_string())
                .unwrap_or_default();
            Span::styled(at, Style::default().fg(MUTED))
        };
        let mut detail = Vec::new();
        if let Some(project) = task["project"].as_str() {
            detail.push(Span::styled(
                format!("{} ", side(project, width)),
                Style::default().fg(MUTED),
            ));
        }
        detail.push(label);
        lines.push(entry(
            Span::styled(
                format!("{} ", icons.get(Icon::Task)),
                Style::default().fg(MUTED),
            ),
            text(&task["title"]),
            &team::Tags::default(),
            detail,
            width,
        ));
    }
}

/// A drawn column: where its lines start, its scroll, and its entries.
struct Column {
    area: Rect,
    scroll: usize,
    places: Vec<Place>,
}

/// A bordered column, scrolled to keep the selected entry in view and
/// highlighting it when the list has the keyboard.
fn column(
    frame: &mut Frame,
    area: Rect,
    mut lines: Vec<Line<'static>>,
    places: Vec<Place>,
    selected: Option<usize>,
) -> Column {
    let selected = places
        .iter()
        .find(|place| Some(place.entry) == selected)
        .map(|place| place.line);
    if let Some(line) = selected.and_then(|line| lines.get_mut(line)) {
        *line = std::mem::take(line).style(Style::default().bg(SURFACE));
    }
    let visible = usize::from(area.height.saturating_sub(2));
    let scroll = selected.map_or(0, |line| (line + 2).saturating_sub(visible));
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll as u16, 0)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(SURFACE))
                .padding(ratatui::widgets::Padding::horizontal(1)),
        ),
        area,
    );
    Column {
        area,
        scroll,
        places,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overview() -> Value {
        json!({
            "as_of_ms": 0,
            "attention": [{"pid":3,"provider":"codex","pane":"%3","state":"question","title":"Ask","project":"a","updated_ms":0,"detail":"","process_key":"p3"}],
            "running": [{"pid":4,"provider":"claude","pane":"%4","state":"running","title":"Work","project":"a","updated_ms":0,"detail":"Editing","process_key":"p4"}],
            "ready": [],
            "ended": [{"pid":5,"provider":"omp","pane":"","state":"exited","title":"Old","project":"b","updated_ms":0,"detail":""}],
            "projects": [{"name":"a","attention":1,"running":1,"ready":0}],
            "schedules": {"available":true,"worker_running":true,"next":[{"id":"daily","provider":"codex","project":"a","prompt":"Report","next_ms":0}],"problems":[]},
            "tasks": {"available":true,"items":[{"id":"t1","title":"Pay","overdue":true}]},
        })
    }

    #[test]
    fn the_side_panel_marks_a_muted_agent() {
        let mut overview = overview();
        overview["running"][0]["muted"] = true.into();
        let icons = IconSet::detect(crate::config::Icons::Text);
        let muted = icons.get(Icon::Muted);
        let (mut lines, mut places, mut index) = (Vec::new(), Vec::new(), 0);
        for key in ["attention", "running"] {
            agent_section(
                &overview,
                key,
                (key, "none"),
                &icons,
                &team::Roster::default(),
                60,
                Utc::now(),
                None,
                &mut index,
                &mut lines,
                &mut places,
            );
        }
        let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        let marked = |title: &str| {
            text.iter()
                .find(|line| line.contains(title))
                .unwrap()
                .contains(muted)
        };
        assert!(marked("Work") && !marked("Ask"), "{text:?}");
    }

    #[test]
    fn the_side_panel_tags_managers_and_names_each_members_manager() {
        let mut overview = overview();
        overview["running"][0]["conversation_key"] = "lead".into();
        overview["attention"][0]["conversation_key"] = "member".into();
        let mut teams = team::Roster::default();
        teams.add("lead", true, None, "Work");
        teams.add("member", false, Some("lead"), "Ask");
        let icons = IconSet::detect(crate::config::Icons::Text);
        let (mut lines, mut places, mut index) = (Vec::new(), Vec::new(), 0);
        for key in ["attention", "running"] {
            agent_section(
                &overview,
                key,
                (key, "none"),
                &icons,
                &teams,
                60,
                Utc::now(),
                None,
                &mut index,
                &mut lines,
                &mut places,
            );
        }
        let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        assert!(
            text.iter().any(|line| line.contains("[Manager] Work")),
            "{text:?}"
        );
        assert!(
            text.iter().any(|line| line.contains("Ask ↳ Work")),
            "{text:?}"
        );
    }

    fn board() -> Value {
        json!({
            "as_of_ms": 0,
            "windows": [
                {"key":"k3","title":"Ask","provider":"codex","project":"a","state":"question","updated_ms":0,"pane":"%3","pid":3,"process_key":"p3","conversation_key":"k3","x":0,"y":0,"w":80,"h":24},
                {"key":"k4","parent":"k3","title":"Work","provider":"claude","project":"a","state":"running","updated_ms":0,"pane":"%4","pid":4,"process_key":"p4","conversation_key":"k4","x":84,"y":0,"w":80,"h":24},
            ],
            "frames": [{"project":"a","state":"attention","x":-2,"y":-3,"w":168,"h":28}],
        })
    }

    type Log = Arc<Mutex<Vec<(String, Value)>>>;

    /// A screen fed by hand, whose worker calls are only recorded.
    fn screen() -> (Screen, mpsc::SyncSender<Read>, Log) {
        let (sender, results) = mpsc::sync_channel(4);
        let (refresh, _requests) = mpsc::sync_channel(1);
        let log = Arc::new(Mutex::new(Vec::new()));
        let agents = json!({"agents":[
            {"id":"a1","process_key":"p3","pid":3,"state":"input","question_pending":true},
            {"id":"a2","process_key":"p4","pid":4,"state":"running","question_pending":false},
        ]});
        let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), agents), true);
        sender
            .send(Read {
                canvas: Ok(board()),
                overview: Ok(overview()),
                teams: None,
            })
            .unwrap();
        screen.poll();
        (screen, sender, log)
    }

    fn drawn(screen: &Screen, width: u16, height: u16, compact: bool) -> Buffer {
        let icons = IconSet::detect(crate::config::Icons::Text);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| screen.draw(frame, &Keys::default(), &icons, false, None, compact))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn draw(screen: &Screen, width: u16, height: u16, compact: bool) -> String {
        let buffer = drawn(screen, width, height, compact);
        (0..buffer.area.height)
            .map(|row| {
                (0..buffer.area.width)
                    .map(|column| buffer[(column, row)].symbol().to_owned())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(screen: &mut Screen, code: KeyCode) -> Outcome {
        screen.key(KeyEvent::from(code), &Keys::default())
    }

    fn wait(log: &Log, method: &str) -> Value {
        for _ in 0..400 {
            if let Some((_, params)) = log.lock().unwrap().iter().find(|(m, _)| m == method) {
                return params.clone();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{method} was never called");
    }

    #[test]
    fn a_wide_overview_shows_the_board_with_the_panel_beside_it() {
        let (screen, _, _) = screen();
        let wide = draw(&screen, 200, 50, false);
        assert!(wide.contains("● a"), "{wide}");
        assert!(wide.contains("Ask") && wide.contains("Work"));
        // The panel: what needs the owner, comes up, is due, and ended.
        for text in ["Needs you", "Coming up", "Today", "Recently ended", "Pay"] {
            assert!(wide.contains(text), "{text}\n{wide}");
        }
        // Running agents are on the board, not in the panel.
        assert!(!wide.contains("Working"), "{wide}");
        // Narrower, the board has the screen to itself.
        let narrow = draw(&screen, 140, 40, false);
        assert!(
            narrow.contains("● a") && !narrow.contains("Coming up"),
            "{narrow}"
        );
    }

    #[test]
    fn project_files_that_need_the_owner_follow_the_agents_that_do() {
        let (mut screen, sender, _) = screen();
        let mut next = overview();
        next["project_files"] = json!([
            {"folder":"/p/shop","project":"shop","state":"untrusted","trusted":false,"error":null,"pending":[]},
            {"folder":"/p/api","project":"api","state":"untrusted","trusted":false,"error":"unknown key","pending":[]},
            {"folder":"/p/web","project":"web","state":"trusted","trusted":true,"error":null,
             "pending":[{"kind":"agent","id":"x"},{"kind":"schedule","id":"y"}]},
        ]);
        sender
            .send(Read {
                canvas: Ok(board()),
                overview: Ok(next),
                teams: None,
            })
            .unwrap();
        screen.poll();
        let compact = draw(&screen, 80, 40, true);
        for text in [
            "Project files 3",
            "⚿ shop · muxscope.toml",
            "waiting for trust",
            "‼ api · muxscope.toml",
            "invalid",
            "⧗ web · muxscope.toml",
            "2 awaiting approval",
        ] {
            assert!(compact.contains(text), "{text}\n{compact}");
        }
        let entries = screen.entries();
        assert_eq!(entries[1], Entry::ProjectFile("/p/shop".into()));
        assert_eq!(entries[3], Entry::ProjectFile("/p/web".into()));
        // Its own section for Tab, between the agents that need the owner and
        // those working; Enter opens it.
        press(&mut screen, KeyCode::Tab);
        assert_eq!(screen.entries()[screen.selected], entries[1]);
        press(&mut screen, KeyCode::Tab);
        assert!(matches!(
            screen.entries()[screen.selected],
            Entry::Agent { pid: 4, .. }
        ));
        screen.selected = 1;
        assert!(
            matches!(press(&mut screen, KeyCode::Enter), Outcome::Open(entry) if entry == entries[1])
        );
    }

    #[test]
    fn a_compact_overview_is_the_list_of_everything() {
        let (mut screen, sender, _) = screen();
        let compact = draw(&screen, 80, 30, true);
        for text in [
            "Needs you",
            "Working",
            "Ready",
            "Coming up",
            "Recently ended",
        ] {
            assert!(compact.contains(text), "{text}\n{compact}");
        }
        assert!(!compact.contains("● a"), "{compact}");
        let entries = screen.entries();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[2], Entry::Schedule("daily".into()));
        assert_eq!(entries[3], Entry::Task("t1".into()));
        assert_eq!(
            entries[4],
            Entry::Agent {
                pid: 5,
                provider: "omp".into(),
                pane: String::new(),
                exited: true
            }
        );
        // Tab goes to the next section's first entry, Shift+Tab back.
        press(&mut screen, KeyCode::Tab);
        assert_eq!(screen.entries()[screen.selected], entries[1]);
        press(&mut screen, KeyCode::BackTab);
        press(&mut screen, KeyCode::BackTab);
        assert_eq!(screen.entries()[screen.selected], entries[4]);
        // An ended conversation opens in the history, where Enter restores it.
        assert!(
            matches!(press(&mut screen, KeyCode::Enter), Outcome::Open(entry) if entry == entries[4])
        );
        // The selection keeps its entry as the lists change.
        screen.selected = 2;
        let mut next = overview();
        next["attention"].as_array_mut().unwrap().push(
            json!({"pid":6,"provider":"codex","pane":"%6","state":"approval","title":"Approve","project":"a","updated_ms":0}),
        );
        sender
            .send(Read {
                canvas: Ok(board()),
                overview: Ok(next),
                teams: None,
            })
            .unwrap();
        screen.poll();
        assert_eq!(
            screen.entries()[screen.selected],
            Entry::Schedule("daily".into())
        );
        assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
    }

    #[test]
    fn the_board_selects_moves_and_acts_on_its_windows() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        // The question is selected first; arrows walk the board.
        assert_eq!(screen.canvas.selected().unwrap().key, "k3");
        press(&mut screen, KeyCode::Right);
        assert_eq!(screen.canvas.selected().unwrap().key, "k4");
        assert!(matches!(
            press(&mut screen, KeyCode::Char('S')),
            Outcome::Act(Action::Stop, Entry::Agent { pid: 4, .. })
        ));
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Open(Entry::Agent {
                pid: 4,
                exited: false,
                ..
            })
        ));
        // Move mode: arrows move it, Enter drops it and saves the place.
        press(&mut screen, KeyCode::Char('m'));
        assert_eq!(screen.canvas.moving(), Some(false));
        let step = screen.canvas.nudge_step(false);
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Right);
        // A tree key means nothing while moving.
        assert!(matches!(
            press(&mut screen, KeyCode::Char('S')),
            Outcome::Stay
        ));
        press(&mut screen, KeyCode::Enter);
        assert_eq!(screen.canvas.moving(), None);
        assert_eq!(
            wait(&log, "canvas_move"),
            json!({"moves":[{"key":"k4","x":84 + step.0,"y":step.1}]})
        );
        // Undo sends the old place back.
        log.lock().unwrap().clear();
        press(&mut screen, KeyCode::Char('u'));
        assert_eq!(
            wait(&log, "canvas_move"),
            json!({"moves":[{"key":"k4","x":84,"y":0}]})
        );
        // Tidy asks first.
        log.lock().unwrap().clear();
        press(&mut screen, KeyCode::Char('T'));
        assert!(draw(&screen, 140, 40, false).contains("Tidy the board"));
        press(&mut screen, KeyCode::Esc);
        assert!(!screen.tidy);
        press(&mut screen, KeyCode::Char('T'));
        press(&mut screen, KeyCode::Enter);
        wait(&log, "canvas_tidy");
        // Escape leaves the overview.
        assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
    }

    #[test]
    fn a_hint_selects_its_window_without_moving_the_view_and_enter_opens_it() {
        let (mut screen, sender, _) = screen();
        // Twelve windows, three to a row: ten digits, then letters.
        let windows: Vec<Value> = (0..12)
            .map(|index| {
                json!({"key":format!("w{index}"),"title":format!("Agent {index}"),"provider":"codex",
                    "project":"a","state":"idle","updated_ms":0,"pane":format!("%{index}"),
                    "pid":100 + index,"process_key":format!("p{index}"),"conversation_key":format!("w{index}"),
                    "x":index % 3 * 84,"y":index / 3 * 27,"w":80,"h":24})
            })
            .collect();
        sender
            .send(Read {
                canvas: Ok(json!({"as_of_ms":0,"windows":windows,
                    "frames":[{"project":"a","state":"ready","x":-2,"y":-3,"w":248,"h":109}]})),
                overview: Ok(overview()),
                teams: None,
            })
            .unwrap();
        screen.poll();
        let buffer = drawn(&screen, 140, 40, false);
        let hinted = |buffer: &Buffer| {
            buffer
                .content()
                .iter()
                .filter(|cell| cell.bg == YELLOW)
                .map(|cell| cell.symbol().to_owned())
                .collect::<String>()
        };
        assert_eq!(hinted(&buffer), "0123456789babb");
        let zoom = screen.canvas.zoom();
        // Where it shows, in cells: the selection's title bar changes the
        // text's length, not its places.
        let place = |text: &str| {
            text.lines().enumerate().find_map(|(row, line)| {
                line.find("Agent 7")
                    .map(|at| (row, line[..at].chars().count()))
            })
        };
        let before = place(&draw(&screen, 140, 40, false));
        press(&mut screen, KeyCode::Char('4'));
        assert_eq!(screen.canvas.selected().unwrap().key, "w4");
        // Two letters: the first narrows the hints, the second selects.
        press(&mut screen, KeyCode::Char('b'));
        let text = draw(&screen, 140, 40, false);
        assert!(text.contains("Jump: b…"), "{text}");
        assert_eq!(hinted(&drawn(&screen, 140, 40, false)), "babb");
        press(&mut screen, KeyCode::Char('b'));
        assert_eq!(screen.canvas.selected().unwrap().key, "w11");
        assert_eq!(screen.canvas.zoom(), zoom);
        assert_eq!(place(&draw(&screen, 140, 40, false)), before);
        assert!(before.is_some());
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Open(Entry::Agent { pid: 111, .. })
        ));
        // Esc ends a jump half typed and leaves the overview open.
        press(&mut screen, KeyCode::Char('b'));
        assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
        assert!(screen.jump.is_none());
        assert_eq!(screen.canvas.selected().unwrap().key, "w11");
        // Board keys are never hints: m moves the selected window.
        press(&mut screen, KeyCode::Char('m'));
        assert_eq!(screen.canvas.moving(), Some(false));
    }

    #[test]
    fn a_message_types_freely_and_goes_to_its_exact_agent() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        press(&mut screen, KeyCode::Char('i'));
        for character in "Stop x".chars() {
            assert!(matches!(
                press(&mut screen, KeyCode::Char(character)),
                Outcome::Stay
            ));
        }
        assert!(draw(&screen, 140, 40, false).contains("Message Ask"));
        assert_eq!(screen.prompt.as_ref().unwrap().text, "Stop x");
        press(&mut screen, KeyCode::Enter);
        assert_eq!(
            wait(&log, "send_message"),
            json!({"id":"a1","text":"Stop x"})
        );
        for _ in 0..400 {
            screen.poll();
            if screen.prompt.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(screen.prompt.is_none());
        assert_eq!(screen.status, Some(("Sent to Ask.".into(), false)));
    }

    #[test]
    fn the_menu_offers_interrupt_only_while_its_agent_runs() {
        let running = menu_items("running", true, true);
        assert_eq!(
            running
                .iter()
                .map(|(action, label, _)| (*action, *label))
                .collect::<Vec<_>>(),
            [
                (Action::Interrupt, "Interrupt"),
                (Action::Confirm, "Open its pane"),
                (Action::Prompt, "Message"),
                (Action::PreviewEnter, "Type into its terminal"),
                (Action::Rename, "Rename"),
                (Action::Schedule, "Schedule"),
                (Action::ProjectColor, "Project color…"),
                (Action::Mute, "Mute or unmute"),
                (Action::Stop, "Stop"),
                (Action::Close, "Close its terminal"),
            ]
        );
        assert!(running.iter().all(|(_, _, enabled)| *enabled));
        // Idle, asking, waiting for an approval, or starting: everything
        // but Interrupt.
        for state in ["idle", "question", "approval", "starting", "unknown"] {
            let items = menu_items(state, true, true);
            assert!(!items[0].2, "{state}");
            assert!(items[1..].iter().all(|(_, _, enabled)| *enabled), "{state}");
        }
        // Typing needs a pane on the board.
        assert!(!menu_items("running", false, true)[3].2);
        assert!(!menu_items("running", true, false)[3].2);
        // A separator after Interrupt and before Stop, as in the apps.
        assert_eq!(
            menu_rows(),
            [
                Some(0),
                None,
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                Some(5),
                Some(6),
                Some(7),
                None,
                Some(8),
                Some(9)
            ]
        );
    }

    #[test]
    fn the_actions_menu_does_what_each_key_does_and_sends_nothing_itself() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        // The question is selected; its menu opens beside its window with
        // Open picked, each item showing its key.
        assert!(matches!(
            press(&mut screen, KeyCode::Char('a')),
            Outcome::Stay
        ));
        let text = draw(&screen, 140, 40, false);
        for row in [
            "Interrupt",
            "Open its pane",
            "Message",
            "Type into its terminal   Shift+Enter",
            "Rename",
            "Schedule",
            "Project color…",
            "Stop",
            "Close its terminal",
        ] {
            assert!(text.contains(row), "{row}\n{text}");
        }
        assert!(text.contains("▌Open its pane"), "{text}");
        assert!(
            text.contains("Enter\u{a0}choose") && text.contains("Esc\u{a0}close"),
            "{text}"
        );
        // It opens under its window's top-right corner, inside the board.
        let window = screen.canvas.selected_area().unwrap();
        let rows = screen.menu_area.get();
        assert_eq!(rows.right() + 1, window.right(), "{rows:?} {window:?}");
        assert_eq!(rows.y, window.y + 2, "{rows:?} {window:?}");
        // Esc closes the menu, not the overview.
        assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
        assert!(screen.menu.is_none());
        // Interrupt cannot act on a question: the arrows pass it by.
        press(&mut screen, KeyCode::Char('a'));
        press(&mut screen, KeyCode::Up);
        assert_eq!(screen.menu.as_ref().unwrap().selected, 9);
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Down);
        assert_eq!(screen.menu.as_ref().unwrap().selected, 2);
        // Enter picks Message: the message box, as i opens it.
        press(&mut screen, KeyCode::Enter);
        assert!(screen.menu.is_none());
        assert_eq!(screen.prompt.as_ref().unwrap().title, "Ask");
        press(&mut screen, KeyCode::Esc);
        // An item's own key works in the menu: S is the tree's stop.
        press(&mut screen, KeyCode::Char('a'));
        assert!(matches!(
            press(&mut screen, KeyCode::Char('S')),
            Outcome::Act(Action::Stop, Entry::Agent { pid: 3, .. })
        ));
        assert!(screen.menu.is_none());
        press(&mut screen, KeyCode::Char('a'));
        assert!(matches!(
            press(&mut screen, KeyCode::Char('R')),
            Outcome::Act(Action::Rename, Entry::Agent { pid: 3, .. })
        ));
        // A configured interrupt key refuses the question, sending nothing.
        let keys: Keys = toml::from_str("interrupt = ['I']").unwrap();
        screen.key(KeyEvent::from(KeyCode::Char('a')), &keys);
        screen.key(KeyEvent::from(KeyCode::Char('I')), &keys);
        assert!(screen.menu.is_none());
        assert_eq!(
            screen.status,
            Some((
                "Ask isn't working on a turn; nothing was sent.".into(),
                true
            ))
        );
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
        // The running agent's Interrupt goes to the worker for its exact id.
        press(&mut screen, KeyCode::Right);
        press(&mut screen, KeyCode::Char('a'));
        press(&mut screen, KeyCode::Up);
        assert_eq!(screen.menu.as_ref().unwrap().selected, 0);
        press(&mut screen, KeyCode::Enter);
        assert_eq!(wait(&log, "interrupt_agent"), json!({"id": "a2"}));
        for _ in 0..400 {
            screen.poll();
            if screen.interrupting.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(screen.status, Some(("Interrupted Work.".into(), false)));
        let methods: Vec<String> = log.lock().unwrap().iter().map(|(m, _)| m.clone()).collect();
        assert_eq!(methods, ["list_agents", "interrupt_agent"]);
    }

    #[test]
    fn a_right_click_opens_the_menu_of_the_window_under_it() {
        let (mut screen, _, _) = screen();
        draw(&screen, 140, 40, false);
        screen.canvas.select_process("p4");
        let work = screen.canvas.selected_area().unwrap();
        screen.canvas.select_process("p3");
        let click = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        let (column, row) = (work.x + 4, work.y + 5);
        screen.mouse(click(MouseEventKind::Down(MouseButton::Right), column, row));
        assert_eq!(screen.canvas.selected().unwrap().key, "k4");
        assert_eq!(screen.menu.as_ref().unwrap().process_key, "p4");
        // At the pointer.
        let text = draw(&screen, 140, 40, false);
        let rows = screen.menu_area.get();
        assert_eq!((rows.x, rows.y), (column + 1, row + 1), "{text}");
        // Clicking an item picks it.
        let message = menu_rows().iter().position(|row| *row == Some(2)).unwrap() as u16;
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Left),
            rows.x + 3,
            rows.y + message,
        ));
        assert!(screen.menu.is_none());
        assert_eq!(screen.prompt.as_ref().unwrap().title, "Work");
        press(&mut screen, KeyCode::Esc);
        // A click beside it closes it; so does a right-click on the empty
        // board, which opens nothing.
        screen.mouse(click(MouseEventKind::Down(MouseButton::Right), column, row));
        draw(&screen, 140, 40, false);
        assert!(screen.menu.is_some());
        let board = screen.shown.get().board;
        let empty = (board.x + 1, board.bottom() - 2);
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Left),
            empty.0,
            empty.1,
        ));
        assert!(screen.menu.is_none());
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Right),
            empty.0,
            empty.1,
        ));
        assert!(screen.menu.is_none());
        assert_eq!(screen.canvas.selected().unwrap().key, "k4");
    }

    /// Each recorded `canvas_color` call's parameters.
    fn colorings(log: &Log) -> Vec<Value> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == "canvas_color")
            .map(|(_, params)| params.clone())
            .collect()
    }

    #[test]
    fn the_picker_moves_between_colors_and_applies_one_through_the_worker() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        // c opens the picker for the selected window's project, whose frame
        // has the first color.
        press(&mut screen, KeyCode::Char('c'));
        let picker = screen.picker.as_ref().unwrap();
        assert_eq!(
            (picker.project.as_str(), picker.current, picker.selected),
            ("a", 0, 0)
        );
        let buffer = drawn(&screen, 140, 40, false);
        let text = draw(&screen, 140, 40, false);
        assert!(text.contains("Color of a"), "{text}");
        assert!(
            text.contains("Enter\u{a0}apply") && text.contains("Esc\u{a0}cancel"),
            "{text}"
        );
        assert!(text.contains("←→↑↓\u{a0}choose"), "{text}");
        // Two rows of six swatches in hue order; the current one marked and
        // boxed, as chosen.
        let swatches = screen.swatches.borrow().clone();
        assert_eq!(
            swatches.iter().map(|(_, color)| *color).collect::<Vec<_>>(),
            (0..12).collect::<Vec<u8>>()
        );
        let (first, _) = swatches[0];
        assert_eq!(swatches[6].0.y, first.y + 3);
        assert_eq!(swatches[1].0.x, first.x + first.width);
        let row = |y: u16| {
            (first.x..first.x + 6 * first.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        assert_eq!(row(first.y), format!("╭─────╮{}", " ".repeat(35)));
        assert_eq!(row(first.y + 1), format!("│██●██│{}", " █████ ".repeat(5)));
        assert_eq!(row(first.y + 4), " █████ ".repeat(6));
        assert_eq!(
            buffer[(first.x + 1, first.y + 1)].fg,
            canvas_ui::project_color(0)
        );
        assert_eq!(
            buffer[(first.x + 3, first.y + 1)].bg,
            canvas_ui::project_color(0)
        );
        assert_eq!(
            buffer[(first.x + 8, first.y + 1)].fg,
            canvas_ui::project_color(1)
        );
        // Arrows move between colors, the frame and the picker's border
        // showing each; Up and Down go a row, and they wrap around.
        for (key, color) in [
            (KeyCode::Right, 1),
            (KeyCode::Down, 7),
            (KeyCode::Up, 1),
            (KeyCode::Left, 0),
            (KeyCode::Left, 11),
            (KeyCode::Right, 0),
            (KeyCode::End, 11),
            (KeyCode::Home, 0),
            (KeyCode::Char('l'), 1),
        ] {
            press(&mut screen, key);
            assert_eq!(screen.picker.as_ref().unwrap().selected, color, "{key:?}");
            assert_eq!(screen.canvas.color("a"), Some(color), "{key:?}");
        }
        let buffer = drawn(&screen, 140, 40, false);
        let picker = screen.picker_area.get();
        assert_eq!(buffer[(picker.x, picker.y)].symbol(), "╭");
        assert_eq!(buffer[(picker.x, picker.y)].fg, canvas_ui::project_color(1));
        let text = draw(&screen, 140, 40, false);
        assert!(
            text.contains("│█████│"),
            "the chosen swatch is boxed\n{text}"
        );
        // Esc puts the frame's color back and sends nothing.
        assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
        assert!(screen.picker.is_none());
        assert_eq!(screen.canvas.color("a"), Some(0));
        assert!(!draw(&screen, 140, 40, false).contains("Color of a"));
        // So does the picker's own key.
        press(&mut screen, KeyCode::Char('c'));
        press(&mut screen, KeyCode::Right);
        press(&mut screen, KeyCode::Char('c'));
        assert!(screen.picker.is_none());
        assert_eq!(screen.canvas.color("a"), Some(0));
        // Enter on the color it has closes it, sending nothing.
        press(&mut screen, KeyCode::Char('c'));
        press(&mut screen, KeyCode::Enter);
        assert!(screen.picker.is_none());
        std::thread::sleep(Duration::from_millis(50));
        assert!(colorings(&log).is_empty(), "{:?}", log.lock().unwrap());
        // Enter on another applies it through the worker, the frame
        // showing it meanwhile; the board is read again once it is saved.
        press(&mut screen, KeyCode::Char('c'));
        press(&mut screen, KeyCode::Right);
        press(&mut screen, KeyCode::Right);
        press(&mut screen, KeyCode::Enter);
        assert!(screen.picker.is_none());
        assert_eq!(screen.canvas.color("a"), Some(2));
        assert_eq!(
            wait(&log, "canvas_color"),
            json!({"project": "a", "color": 2})
        );
        for _ in 0..400 {
            screen.poll();
            if screen.saving.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(screen.saving.is_empty());
        assert_eq!(screen.status, None);
        assert_eq!(screen.canvas.color("a"), Some(2));
        assert_eq!(colorings(&log).len(), 1);
    }

    #[test]
    fn the_menu_and_a_right_click_on_a_header_open_the_picker() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        // The menu's item opens it for the window's project, as c does.
        press(&mut screen, KeyCode::Char('a'));
        let text = draw(&screen, 140, 40, false);
        let line = text
            .lines()
            .find(|line| line.contains("Project color…"))
            .unwrap();
        let after = &line[line.find("Project color…").unwrap() + "Project color…".len()..];
        assert!(after.trim_start().starts_with("c "), "{text}");
        press(&mut screen, KeyCode::Char('c'));
        assert!(screen.menu.is_none());
        assert_eq!(screen.picker.as_ref().unwrap().project, "a");
        press(&mut screen, KeyCode::Esc);
        press(&mut screen, KeyCode::Char('a'));
        let item = MENU
            .iter()
            .position(|(action, _)| *action == Action::ProjectColor)
            .unwrap();
        while screen.menu.as_ref().unwrap().selected != item {
            press(&mut screen, KeyCode::Down);
        }
        press(&mut screen, KeyCode::Enter);
        assert_eq!(screen.picker.as_ref().unwrap().project, "a");
        press(&mut screen, KeyCode::Esc);
        // A right-click on the frame's header opens it there, keeping the
        // selection.
        let click = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        let text = draw(&screen, 140, 40, false);
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("● a "))
            .unwrap();
        let column = line[..line.find("● a ").unwrap()].chars().count() as u16;
        let selected = screen.canvas.selected().unwrap().key.clone();
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Right),
            column + 2,
            row as u16,
        ));
        assert_eq!(screen.picker.as_ref().unwrap().project, "a");
        assert_eq!(screen.canvas.selected().unwrap().key, selected);
        // The pointer over a swatch chooses it; a click elsewhere in the
        // picker keeps it open, and outside it puts the color back.
        draw(&screen, 140, 40, false);
        let swatches = screen.swatches.borrow().clone();
        let (area, color) = swatches[9];
        screen.mouse(click(MouseEventKind::Moved, area.x + 2, area.y + 1));
        assert_eq!(screen.picker.as_ref().unwrap().selected, color);
        assert_eq!(screen.canvas.color("a"), Some(9));
        let picker = screen.picker_area.get();
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Left),
            picker.x + 1,
            picker.bottom() - 2,
        ));
        assert!(screen.picker.is_some());
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Left),
            picker.x.saturating_sub(2),
            picker.y,
        ));
        assert!(screen.picker.is_none());
        assert_eq!(screen.canvas.color("a"), Some(0));
        assert!(colorings(&log).is_empty());
        // A click on a swatch applies its color.
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Right),
            column + 2,
            row as u16,
        ));
        draw(&screen, 140, 40, false);
        let (area, color) = screen.swatches.borrow()[4];
        screen.mouse(click(
            MouseEventKind::Down(MouseButton::Left),
            area.x + 3,
            area.y + 1,
        ));
        assert!(screen.picker.is_none());
        assert_eq!(
            wait(&log, "canvas_color"),
            json!({"project": "a", "color": color})
        );
        assert_eq!(screen.canvas.color("a"), Some(4));
    }

    #[test]
    fn a_refused_color_shows_the_error_and_the_workers_color() {
        let (mut screen, sender, _) = screen();
        draw(&screen, 140, 40, false);
        screen.canvas.hold_color("a", 5);
        let (result, receiver) = mpsc::channel();
        result
            .send((
                Change::Color("a".into()),
                Err("unknown method canvas_color".into()),
            ))
            .unwrap();
        screen.saving.push(receiver);
        screen.poll();
        assert_eq!(screen.canvas.color("a"), Some(0));
        assert_eq!(
            screen.status,
            Some((
                "Not saved, and not tried again: unknown method canvas_color".into(),
                true
            ))
        );
        // A picker whose project leaves the board closes.
        press(&mut screen, KeyCode::Char('c'));
        assert!(screen.picker.is_some());
        let mut empty = board();
        empty["windows"] = json!([]);
        empty["frames"] = json!([]);
        sender
            .send(Read {
                canvas: Ok(empty),
                overview: Ok(overview()),
                teams: None,
            })
            .unwrap();
        screen.poll();
        assert!(screen.picker.is_none());
        assert_eq!(
            screen.status,
            Some(("a left the board; its color picker closed.".into(), true))
        );
    }

    /// The board with a schedule's note above its windows and an ended
    /// agent beside them.
    fn origins() -> Value {
        let mut board = board();
        board["windows"].as_array_mut().unwrap().push(json!(
            {"key":"k9","title":"Planner","provider":"claude","project":"a","state":"exited","updated_ms":9,"pane":"","conversation_key":"k9","exited":true,"x":168,"y":0,"w":80,"h":24}
        ));
        board["notes"] = json!([
            {"key":"schedule:daily:a","kind":"schedule","id":"daily","title":"daily","detail":"Report","project":"a","x":0,"y":-30,"w":80,"h":6}
        ]);
        board
    }

    #[test]
    fn a_note_opens_its_schedule_and_nothing_else() {
        let (mut screen, sender, log) = screen();
        sender
            .send(Read {
                canvas: Ok(origins()),
                overview: Ok(overview()),
                teams: None,
            })
            .unwrap();
        screen.poll();
        draw(&screen, 200, 50, false);
        assert_eq!(screen.canvas.selected().unwrap().key, "k3");
        press(&mut screen, KeyCode::Up);
        assert_eq!(screen.canvas.selected().unwrap().schedule(), Some("daily"));
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Open(Entry::Schedule(id)) if id == "daily"
        ));
        // An agent's keys say what the note is, and send nothing.
        for key in ['S', 'x', 'i', 'a', 'R'] {
            assert!(
                matches!(press(&mut screen, KeyCode::Char(key)), Outcome::Stay),
                "{key}"
            );
            assert!(
                screen
                    .status
                    .as_ref()
                    .is_some_and(|(text, _)| text.contains("A schedule started")),
                "{key}: {:?}",
                screen.status
            );
            assert!(screen.prompt.is_none() && screen.menu.is_none(), "{key}");
        }
        assert!(screen.typing_target().is_none());
        // Its project's color is chosen from it too.
        press(&mut screen, KeyCode::Char('c'));
        assert_eq!(screen.picker.as_ref().unwrap().project, "a");
        press(&mut screen, KeyCode::Esc);
        // A click on its body opens it.
        screen.canvas.full_size();
        draw(&screen, 200, 50, false);
        let note = screen.canvas.selected_area().unwrap();
        assert_eq!(note.height, 6);
        assert!(matches!(
            screen.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: note.x + 5,
                row: note.y + 3,
                modifiers: KeyModifiers::empty(),
            }),
            Outcome::Open(Entry::Schedule(id)) if id == "daily"
        ));
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    }

    #[test]
    fn an_ended_agent_is_restored_or_deleted_and_takes_no_input() {
        let (mut screen, sender, log) = screen();
        sender
            .send(Read {
                canvas: Ok(origins()),
                overview: Ok(overview()),
                teams: None,
            })
            .unwrap();
        screen.poll();
        draw(&screen, 200, 50, false);
        press(&mut screen, KeyCode::Right);
        press(&mut screen, KeyCode::Right);
        assert_eq!(screen.canvas.selected().unwrap().key, "k9");
        let text = draw(&screen, 200, 50, false);
        assert!(text.contains("Planner · ended"), "{text}");
        assert!(
            text.contains("Enter\u{a0}restore") && text.contains("x\u{a0}delete"),
            "{text}"
        );
        assert!(screen.typing_target().is_none());
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Open(Entry::Ended(key)) if key == "k9"
        ));
        assert!(matches!(
            press(&mut screen, KeyCode::Char('x')),
            Outcome::Act(Action::Close, Entry::Ended(key)) if key == "k9"
        ));
        // Messages, typing, interrupts, and the tree's other actions are
        // refused before anything is sent.
        let keys: Keys = toml::from_str("interrupt = ['I']").unwrap();
        for key in [
            KeyCode::Char('i'),
            KeyCode::Char('S'),
            KeyCode::Char('R'),
            KeyCode::Char('s'),
            KeyCode::Char('I'),
            KeyCode::Enter,
        ] {
            let event = KeyEvent::new(
                key,
                if key == KeyCode::Enter {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::empty()
                },
            );
            assert!(matches!(screen.key(event, &keys), Outcome::Stay), "{key:?}");
            assert_eq!(
                screen.status,
                Some(("Planner has ended; open it to restore it.".into(), true)),
                "{key:?}"
            );
        }
        assert!(screen.prompt.is_none());
        // Its menu restores it, colors its project, or deletes it.
        press(&mut screen, KeyCode::Char('a'));
        let text = draw(&screen, 200, 50, false);
        for row in ["Restore its conversation", "Delete it from the history"] {
            assert!(text.contains(row), "{row}\n{text}");
        }
        let items = menu_items("exited", false, true);
        let enabled: Vec<Action> = items
            .iter()
            .filter(|(_, _, enabled)| *enabled)
            .map(|(action, _, _)| *action)
            .collect();
        assert_eq!(
            enabled,
            [Action::Confirm, Action::ProjectColor, Action::Close]
        );
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Down);
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Act(Action::Close, Entry::Ended(key)) if key == "k9"
        ));
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    }

    #[test]
    fn the_exited_key_shows_every_ended_agent_on_the_board() {
        let (mut screen, _, log) = screen();
        draw(&screen, 140, 40, false);
        assert!(draw(&screen, 140, 40, false).contains("e\u{a0}ended"));
        press(&mut screen, KeyCode::Char('e'));
        assert!(screen.ended.load(Ordering::Acquire));
        assert_eq!(
            screen.status,
            Some(("The board shows every recently ended agent.".into(), false))
        );
        // Moves and tidies go with the board they were made on.
        press(&mut screen, KeyCode::Char('m'));
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Enter);
        let step = screen.canvas.nudge_step(false);
        assert_eq!(
            wait(&log, "canvas_move"),
            json!({"exited": true, "moves":[{"key":"k3","x":0,"y":step.1}]})
        );
        press(&mut screen, KeyCode::Char('T'));
        press(&mut screen, KeyCode::Enter);
        assert_eq!(wait(&log, "canvas_tidy"), json!({"exited": true}));
        // Again, only the ended agents that started live ones.
        log.lock().unwrap().clear();
        press(&mut screen, KeyCode::Char('e'));
        assert!(!screen.ended.load(Ordering::Acquire));
        press(&mut screen, KeyCode::Char('m'));
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Enter);
        assert!(
            !wait(&log, "canvas_move")
                .as_object()
                .unwrap()
                .contains_key("exited")
        );
    }

    #[test]
    fn the_panel_toggles_and_takes_the_keyboard() {
        let (mut screen, _, _) = screen();
        draw(&screen, 200, 50, false);
        // g moves to the panel, whose selection the board follows.
        press(&mut screen, KeyCode::Char('g'));
        assert!(screen.listing());
        assert!(matches!(
            press(&mut screen, KeyCode::Enter),
            Outcome::Open(Entry::Agent { pid: 3, .. })
        ));
        press(&mut screen, KeyCode::Char('o'));
        assert!(!draw(&screen, 200, 50, false).contains("Coming up"));
        assert!(!screen.listing());
        press(&mut screen, KeyCode::Char('o'));
        assert!(draw(&screen, 200, 50, false).contains("Coming up"));
        // The keys come from the configuration.
        press(&mut screen, KeyCode::Char('?'));
        let help = draw(&screen, 200, 50, false);
        assert!(
            help.contains("Overview keys") && help.contains("Lay every window out again"),
            "{help}"
        );
        press(&mut screen, KeyCode::Esc);
        assert!(!screen.help);
    }

    #[test]
    fn unavailable_tasks_say_why() {
        let (mut screen, sender, _) = screen();
        let mut overview = overview();
        overview["tasks"] = crate::overview::no_tasks(Some("hub timed out".into()));
        sender
            .send(Read {
                canvas: Ok(board()),
                overview: Ok(overview),
                teams: None,
            })
            .unwrap();
        screen.poll();
        let text = draw(&screen, 200, 50, false);
        assert!(
            text.contains("Personal tasks are unavailable: hub timed out"),
            "{text}"
        );
    }

    #[test]
    fn times_read_briefly() {
        let now = DateTime::from_timestamp_millis(1_000_000_000_000).unwrap();
        assert_eq!(ago(1_000_000_000_000 - 30_000, now), "now");
        assert_eq!(ago(0, now), "");
        assert_eq!(ago(1_000_000_000_000 - 5 * 60_000, now), "5m");
        assert_eq!(ago(1_000_000_000_000 - 3 * 3_600_000, now), "3h");
        assert!(when(1_000_000_000_000 + 12 * 60_000, now).ends_with("(in 12m)"));
        // Beyond a week a weekday alone is ambiguous: the date shows.
        let far = DateTime::parse_from_rfc3339("2099-01-04T09:00:00Z").unwrap();
        assert!(when(far.timestamp_millis(), now).contains("2099"));
    }
}
