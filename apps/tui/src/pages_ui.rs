//! The plugins' pages in the chooser: the overview (`w`, or `--overview`
//! from the hosts' key) is the `nav` page a plugin makes home, the
//! dashboard's, and the other `nav` pages sit beside it as tabs. Each is
//! drawn by [`crate::plugin_page`] from what the worker holds
//! (`ui_contributions`, `ui_page`, `ui` events); its actions go through
//! `ui_call`. An agent card is the chooser's own: open, message, answer,
//! interrupt, and the tree's stop, close, rename, schedule, and mute.
use crate::{
    dialog::{self, BLUE, FG, MUTED, RED, SURFACE},
    keys::{Action, Keys},
    plugin_page::{self, Act, Direction, Look, On, Route, View},
};
use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use muxscope_kit::ui::{Filter, Page, Patch};
use muxscope_ui_common::icons::IconSet;
use muxscope_ui_common::team;
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// A card answered here stays hidden while the page still asks for its
/// answers, this long at most.
const RESTORE: Duration = Duration::from_secs(8);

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
    Schedule(String),
    Task(String),
}

pub(crate) enum Outcome {
    Stay,
    Close,
    Open(Entry),
    /// The tree's stop, close, rename, schedule, or mute for this entry.
    Act(Action, Entry),
    /// The launch dialog, in this project.
    NewAgent(Option<String>),
    Schedules,
    Tasks,
    /// A project in the tree, and its `muxscope.toml` when it waits on you.
    Project(String),
}

/// A `nav` contribution: a plugin's entry beside the overview.
#[derive(Clone, Debug, PartialEq)]
struct Nav {
    plugin: String,
    id: String,
    label: String,
    badge: Option<u64>,
    home: bool,
    on: Value,
}

fn navs(listed: &Value) -> Vec<Nav> {
    listed["contributions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["slot"] == "nav")
        // The chooser shows what the apps' Advanced mode does.
        .filter(|entry| {
            entry["modes"]
                .as_array()
                .is_none_or(|modes| modes.iter().any(|mode| mode == "advanced"))
        })
        .filter(|entry| plugin_page::on(&entry["on"]).is_some())
        .map(|entry| Nav {
            plugin: text(&entry["plugin"]).to_owned(),
            id: text(&entry["id"]).to_owned(),
            label: text(&entry["label"]).to_owned(),
            badge: entry["badge"].as_u64(),
            home: entry["home"] == true,
            on: entry["on"].clone(),
        })
        .collect()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A page shown: which plugin's, and its id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Shown {
    plugin: String,
    page: String,
}

/// What the reader sends: the contributions, the shown page as it stands
/// (`None` when it is gone), the projects' colours, and who manages whom.
#[derive(Default)]
struct Read {
    contributions: Option<Value>,
    page: Option<(Shown, Result<Option<Page>, String>)>,
    colors: Option<Value>,
    teams: Option<team::Roster>,
    error: Option<String>,
}

/// The worker, which the screen's actions go through.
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
                    "answer_agent_question" => json!({"id": params["id"], "submitted": true}),
                    "answer_agent_approval" => json!({"id": params["id"], "answered": true}),
                    "read_agent_question" => json!({"id": params["id"], "question": {
                        "id": "q1", "questions": [{"id": "i1", "question": "Ship it?",
                            "options": [{"label": "Yes"}, {"label": "No"}]}]}}),
                    "read_agent_approval" => json!({"id": params["id"], "approval": {
                        "id": "a1", "tool": "Bash", "input": "cargo test"}}),
                    "ui_call" => json!({"notice": "Done"}),
                    _ => json!({}),
                })
            }
        }
    }
}

/// A live agent the owner acts on, as its card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chosen {
    key: String,
    process_key: String,
    pid: u32,
    title: String,
    state: String,
    pane: String,
    project: String,
    person: Option<String>,
}

/// What a card's answer keys send: one question's options, or an approval.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answers {
    Question {
        question: String,
        item: String,
        options: Vec<String>,
    },
    Approval {
        approval: String,
        tool: String,
    },
    /// More than one pick answers it: in its terminal.
    Elsewhere,
}

impl Answers {
    fn labels(&self) -> Vec<String> {
        match self {
            Self::Question { options, .. } => options.clone(),
            Self::Approval { tool, .. } => {
                vec![format!("Approve {tool}"), "Deny".into()]
            }
            Self::Elsewhere => Vec::new(),
        }
    }
}

/// A message for one agent, written in a box at the bottom.
struct Prompt {
    process_key: String,
    pid: u32,
    title: String,
    text: String,
    /// Sent and waiting for the worker; nothing more is typed or sent.
    sending: Option<mpsc::Receiver<Result<String, (String, bool)>>>,
}

/// A card's actions, in the apps' order with Interrupt first: the chooser's
/// own, each its key's action, then the plugin's.
const MENU: [(Action, &str); 9] = [
    (Action::Interrupt, "Interrupt"),
    (Action::Confirm, "Open its pane"),
    (Action::Prompt, "Message"),
    (Action::Rename, "Rename"),
    (Action::Schedule, "Schedule"),
    (Action::ProjectColor, "Project color…"),
    (Action::Mute, "Mute or unmute"),
    (Action::Stop, "Stop"),
    (Action::Close, "Close its terminal"),
];

/// A menu item: the chooser's action, or the plugin's by its place among
/// the node's `actions`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Own(Action),
    Plugin(usize, On),
}

/// The actions menu for one card.
struct Menu {
    key: String,
    items: Vec<(Item, String, bool)>,
    selected: usize,
    at: Option<(u16, u16)>,
}

/// The items for an agent in overview `state`: each with its label and
/// whether it can act. Interrupt only while it runs, as in the apps; an
/// ended agent is restored or deleted from the history.
pub(crate) fn menu_items(state: &str) -> Vec<(Action, &'static str, bool)> {
    let ended = state == "exited";
    MENU.iter()
        .map(|&(action, label)| {
            let enabled = match action {
                Action::Confirm | Action::ProjectColor | Action::Close => true,
                _ if ended => false,
                Action::Interrupt => state == "running",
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

const SWATCH_ROW: u8 = 6;

/// A project's colour picker.
struct Picker {
    project: String,
    person: Option<String>,
    current: u8,
    selected: u8,
}

/// The filter's options in a list: each facet's label, then its options.
struct Filtering {
    selected: usize,
}

pub(crate) struct Screen {
    results: mpsc::Receiver<Read>,
    wanted: Arc<Mutex<Option<Shown>>>,
    refresh: mpsc::SyncSender<()>,
    stop: Arc<AtomicBool>,
    worker: Worker,
    navs: Vec<Nav>,
    read: bool,
    error: Option<String>,
    /// The page shown and how this viewer sees it; `gone` once its plugin
    /// no longer offers it.
    shown: Option<Shown>,
    view: Option<View>,
    gone: bool,
    colors: HashMap<(String, Option<String>), u8>,
    teams: team::Roster,
    /// The focused card's answers, read from its agent, by its node.
    answers: Option<(String, Result<Answers, String>)>,
    reading: Option<(String, mpsc::Receiver<Result<Answers, String>>)>,
    answering: Option<mpsc::Receiver<(String, Result<String, String>)>>,
    answered: HashMap<String, Instant>,
    calls: Vec<mpsc::Receiver<Result<Value, String>>>,
    prompt: Option<Prompt>,
    menu: Option<Menu>,
    menu_area: Cell<Rect>,
    picker: Option<Picker>,
    filtering: Option<Filtering>,
    confirm: Option<(String, On, String)>,
    interrupting: Option<mpsc::Receiver<Result<String, String>>>,
    help: bool,
    status: Option<(String, bool)>,
    /// Opened on its own, as by Alt+w: leaving it closes the chooser.
    pub(crate) standalone: bool,
    /// Where the page was last drawn.
    page_area: Cell<Rect>,
    remembers: bool,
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
        let socket = hosts.socket().to_path_buf();
        let (sender, results) = mpsc::sync_channel(4);
        let (refresh, requests) = mpsc::sync_channel(1);
        let mut screen = Self::with(results, refresh, Worker::Socket(socket.clone()), standalone);
        screen.remembers = true;
        let (stopping, wanted) = (screen.stop.clone(), screen.wanted.clone());
        let _ = std::thread::Builder::new()
            .name("pages".into())
            .spawn(move || {
                watch(
                    &socket,
                    &sender,
                    &requests,
                    &wanted,
                    &stopping,
                    wake.as_ref(),
                )
            });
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
            wanted: Arc::new(Mutex::new(None)),
            refresh,
            stop: Arc::new(AtomicBool::new(false)),
            worker,
            navs: Vec::new(),
            read: false,
            error: None,
            shown: None,
            view: None,
            gone: false,
            colors: HashMap::new(),
            teams: team::Roster::default(),
            answers: None,
            reading: None,
            answering: None,
            answered: HashMap::new(),
            calls: Vec::new(),
            prompt: None,
            menu: None,
            menu_area: Cell::default(),
            picker: None,
            filtering: None,
            confirm: None,
            interrupting: None,
            help: false,
            status: None,
            standalone,
            page_area: Cell::default(),
            remembers: false,
        }
    }

    // MARK: Reading

    pub(crate) fn poll(&mut self) -> Option<Outcome> {
        while let Ok(read) = self.results.try_recv() {
            self.read = true;
            self.error = read.error;
            if let Some(listed) = read.contributions {
                self.navs = navs(&listed);
                if self.shown.is_none() || self.gone {
                    self.open_home();
                }
            }
            if let Some(colors) = read.colors {
                self.colors = list(&colors["colors"])
                    .iter()
                    .filter_map(|entry| {
                        Some((
                            (
                                text(&entry["project"]).to_owned(),
                                entry["person"].as_str().map(str::to_owned),
                            ),
                            u8::try_from(entry["color"].as_u64()?).ok()?,
                        ))
                    })
                    .collect();
            }
            if let Some(teams) = read.teams {
                self.teams = teams;
            }
            if let Some((shown, page)) = read.page
                && Some(&shown) == self.shown.as_ref()
            {
                match page {
                    Ok(Some(page)) => {
                        self.gone = false;
                        match &mut self.view {
                            Some(view) => view.set_page(page),
                            None => {
                                let filter = self.kept_filter(&shown);
                                self.view = Some(View::new(page, filter));
                            }
                        }
                    }
                    Ok(None) => {
                        self.gone = true;
                        self.view = None;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        }
        // A card answered here comes back once the page stops asking, or in
        // a while.
        let asks = |key: &str| {
            self.view
                .as_ref()
                .and_then(|view| view.node(key))
                .is_some_and(|node| node["answers"] == true)
        };
        let kept: HashMap<String, Instant> = self
            .answered
            .iter()
            .filter(|(key, at)| asks(key) && at.elapsed() < RESTORE)
            .map(|(key, at)| (key.clone(), *at))
            .collect();
        self.answered = kept;
        self.poll_work()
    }

    fn poll_work(&mut self) -> Option<Outcome> {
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
        if let Some((key, receiver)) = &self.reading
            && let Ok(answers) = receiver.try_recv()
        {
            self.answers = Some((key.clone(), answers));
            self.reading = None;
        }
        if let Some(Ok((key, result))) = self.answering.as_ref().map(mpsc::Receiver::try_recv) {
            self.answering = None;
            match result {
                Ok(notice) => {
                    self.answered.insert(key, Instant::now());
                    self.answers = None;
                    self.status = Some((notice, false));
                }
                Err(error) => self.status = Some((error, true)),
            }
        }
        let mut follow = None;
        let mut failures = Vec::new();
        self.calls.retain(|receiver| match receiver.try_recv() {
            Ok(Ok(reply)) => {
                follow = Some(reply);
                false
            }
            Ok(Err(error)) => {
                failures.push(error);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        if let Some(error) = failures.pop() {
            self.status = Some((error, true));
        }
        if let Some(reply) = follow {
            if let Some(notice) = reply["notice"].as_str() {
                self.status = Some((notice.to_owned(), false));
            }
            let plugin = self.shown.as_ref().map(|shown| shown.plugin.clone());
            if let (Some(on), Some(plugin)) = (plugin_page::on(&reply["on"]), plugin)
                && !matches!(on, On::Action)
            {
                return Some(self.follow(&plugin, on, "", None));
            }
        }
        // Reads the focused card's answers once.
        self.read_answers();
        None
    }

    /// The home page: the first `nav` entry a plugin made home, else the
    /// first with a page.
    fn open_home(&mut self) {
        let home = self
            .navs
            .iter()
            .find(|nav| nav.home && nav.on["page"].is_string())
            .or_else(|| self.navs.iter().find(|nav| nav.on["page"].is_string()))
            .cloned();
        match home {
            Some(nav) => self.show(&nav.plugin, text(&nav.on["page"])),
            None => {
                self.shown = None;
                self.view = None;
                self.gone = false;
                *self.wanted.lock().unwrap() = None;
            }
        }
    }

    fn show(&mut self, plugin: &str, page: &str) {
        let shown = Shown {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
        };
        if self.shown.as_ref() == Some(&shown) && !self.gone {
            return;
        }
        self.shown = Some(shown.clone());
        self.view = None;
        self.gone = false;
        self.answers = None;
        self.answered.clear();
        *self.wanted.lock().unwrap() = Some(shown);
        let _ = self.refresh.try_send(());
    }

    fn filter_key(shown: &Shown) -> String {
        format!("page_filter:{}/{}", shown.plugin, shown.page)
    }

    /// This viewer's filter for a page, as it was left.
    fn kept_filter(&self, shown: &Shown) -> Filter {
        if !self.remembers {
            return Filter::default();
        }
        serde_json::from_value(crate::ui::remembered_value(&Self::filter_key(shown)))
            .unwrap_or_default()
    }

    fn set_filter(&mut self, filter: Filter) {
        if let (Some(view), Some(shown)) = (&mut self.view, &self.shown) {
            if self.remembers {
                crate::ui::remember_value(
                    &Self::filter_key(shown),
                    serde_json::to_value(&filter).unwrap_or_default(),
                );
            }
            view.set_filter(filter);
        }
    }

    fn look<'a>(&'a self, icons: &'a IconSet, answered: &'a HashSet<String>) -> Look<'a> {
        let answers = match (&self.answers, self.focus()) {
            (Some((key, Ok(answers))), Some(focus)) if *key == focus => Some(answers.labels()),
            _ => None,
        };
        Look {
            icons,
            now: Utc::now(),
            teams: &self.teams,
            colors: &self.colors,
            answers,
            answered,
        }
    }

    /// Lets `change` move the focus with what the page's cards show.
    fn with_view(&mut self, icons: &IconSet, change: impl FnOnce(&mut View, &Look)) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let answered = self.answered_keys();
        change(&mut view, &self.look(icons, &answered));
        self.view = Some(view);
    }

    fn focus(&self) -> Option<String> {
        self.view.as_ref().and_then(|view| view.focus.clone())
    }

    fn answered_keys(&self) -> HashSet<String> {
        self.answered.keys().cloned().collect()
    }

    // MARK: The focused agent

    fn chosen(&self) -> Option<Chosen> {
        let view = self.view.as_ref()?;
        let key = view.focus.clone()?;
        let agent = view.agent(&key)?;
        Some(Chosen {
            key,
            process_key: text(&agent["process_key"]).to_owned(),
            pid: agent_pid(agent),
            title: match text(&agent["title"]) {
                "" => "the agent".to_owned(),
                title => title.to_owned(),
            },
            state: text(&agent["state"]).to_owned(),
            pane: text(&agent["pane"]).to_owned(),
            project: text(&agent["project"]).to_owned(),
            person: agent["shared"]["person"].as_str().map(str::to_owned),
        })
    }

    fn entry(&self) -> Option<Entry> {
        let view = self.view.as_ref()?;
        let agent = view.agent(view.focus.as_deref()?)?;
        Some(Entry::Agent {
            pid: agent_pid(agent),
            provider: text(&agent["provider"]).to_owned(),
            pane: text(&agent["pane"]).to_owned(),
            exited: agent["state"] == "exited",
        })
    }

    /// Reads the focused card's answers from its agent, when its node asks
    /// for them and they are not read yet.
    fn read_answers(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(key) = view.focus.clone() else {
            return;
        };
        let wants = view
            .node(&key)
            .is_some_and(|node| node["answers"] == true && node["kind"] == "agent");
        let held = self.answers.as_ref().is_some_and(|(at, _)| *at == key)
            || self.reading.as_ref().is_some_and(|(at, _)| *at == key);
        if !wants || held {
            return;
        }
        let Some(agent) = self.chosen() else {
            return;
        };
        let worker = self.worker.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(read_answers(&worker, &agent));
        });
        self.reading = Some((key, receiver));
    }

    /// Answers the focused card with its `n`th answer, once.
    fn answer(&mut self, n: usize) {
        let Some(agent) = self.chosen() else {
            return;
        };
        let answers = match &self.answers {
            Some((key, Ok(answers))) if *key == agent.key => answers.clone(),
            _ => {
                self.status = Some((
                    format!(
                        "{} has nothing to answer here; open it to answer.",
                        agent.title
                    ),
                    true,
                ));
                return;
            }
        };
        if self.answering.is_some() || n >= answers.labels().len() {
            return;
        }
        let worker = self.worker.clone();
        let (sender, receiver) = mpsc::channel();
        let key = agent.key.clone();
        std::thread::spawn(move || {
            let _ = sender.send((key, send_answer(&worker, &agent, &answers, n)));
        });
        self.answering = Some(receiver);
    }

    // MARK: Keys

    pub(crate) fn paste(&mut self, pasted: &str) {
        if let Some(prompt) = self.prompt.as_mut().filter(|p| p.sending.is_none()) {
            prompt.text.push_str(&dialog::pasted_line(pasted));
        } else if let Some(view) = self.view.as_mut().filter(|view| view.searching) {
            let mut filter = view.filter.clone();
            filter.query.push_str(&dialog::pasted_line(pasted));
            self.set_filter(filter);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys, icons: &IconSet) -> Outcome {
        self.status = None;
        // A key before the frame that shows the selection acts on it too.
        self.settle();
        let action = keys.page_action(key);
        if self.help {
            if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                self.help = false;
            }
            return Outcome::Stay;
        }
        if let Some((_, on, node)) = &self.confirm {
            let (on, node) = (on.clone(), node.clone());
            match action {
                Some(Action::Confirm) => {
                    self.confirm = None;
                    let plugin = self.shown.as_ref().map(|shown| shown.plugin.clone());
                    if let Some(plugin) = plugin {
                        return self.follow(&plugin, on, &node, None);
                    }
                }
                Some(Action::Cancel | Action::Quit) => self.confirm = None,
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.prompt.is_some() {
            self.prompt_key(key, action);
            return Outcome::Stay;
        }
        if self.picker.is_some() {
            self.picker_key(action);
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            return self.menu_key(action);
        }
        if self.filtering.is_some() {
            self.filter_key_press(key, action);
            return Outcome::Stay;
        }
        if self.view.as_ref().is_some_and(|view| view.searching) {
            self.search_key(key, action);
            return Outcome::Stay;
        }
        // A card's answers, by their number.
        if let KeyCode::Char(digit @ '1'..='9') = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && action.is_none()
        {
            self.answer(usize::from(digit as u8 - b'1'));
            return Outcome::Stay;
        }
        match action {
            Some(Action::Cancel) => {
                if let Some(view) = &self.view
                    && !view.filter.query.is_empty()
                {
                    let mut filter = view.filter.clone();
                    filter.query.clear();
                    self.set_filter(filter);
                    return Outcome::Stay;
                }
                return Outcome::Close;
            }
            Some(Action::Quit | Action::Overview) => return Outcome::Close,
            Some(Action::Help) => self.help = true,
            Some(Action::Search) => {
                if let Some(view) = &mut self.view {
                    view.searching = true;
                }
            }
            Some(Action::Filter) => {
                if self
                    .view
                    .as_ref()
                    .is_some_and(|view| !view.facets().is_empty())
                {
                    self.filtering = Some(Filtering { selected: 0 });
                } else {
                    self.status = Some(("This page has no filters.".into(), true));
                }
            }
            Some(Action::NextProject | Action::PreviousProject) => {
                return self.next_nav(action == Some(Action::NextProject));
            }
            Some(Action::Actions) => self.open_menu(None),
            Some(Action::Up | Action::Down | Action::Collapse | Action::Expand) => {
                let direction = match action {
                    Some(Action::Up) => Direction::Up,
                    Some(Action::Down) => Direction::Down,
                    Some(Action::Collapse) => Direction::Left,
                    _ => Direction::Right,
                };
                self.with_view(icons, |view, look| view.step(direction, look));
            }
            Some(Action::First | Action::Last) => {
                let last = action == Some(Action::Last);
                self.with_view(icons, |view, look| view.end(last, look));
            }
            Some(Action::PageDown | Action::PageUp) => {
                let direction = if action == Some(Action::PageDown) {
                    Direction::Down
                } else {
                    Direction::Up
                };
                self.with_view(icons, |view, look| {
                    for _ in 0..5 {
                        view.step(direction, look);
                    }
                });
            }
            Some(Action::Confirm) => return self.activate(),
            Some(action) if MENU.iter().any(|(item, _)| *item == action) => {
                return self.act(action);
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn search_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(view) = &mut self.view else {
            return;
        };
        let mut filter = view.filter.clone();
        if let KeyCode::Char(character) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            filter.query.push(character);
        } else {
            match action {
                Some(Action::Confirm) => view.searching = false,
                Some(Action::Cancel) => {
                    view.searching = false;
                    filter.query.clear();
                }
                Some(Action::Backspace) => {
                    filter.query.pop();
                }
                Some(Action::ClearInput) => filter.query.clear(),
                _ => return,
            }
        }
        if filter != view.filter {
            self.set_filter(filter);
        }
    }

    /// The filter's rows: `(facet, option)` indices, the facet's heading
    /// row having no option.
    fn filter_rows(&self) -> Vec<(usize, Option<usize>)> {
        let facets = self.view.as_ref().map(View::facets).unwrap_or_default();
        facets
            .iter()
            .enumerate()
            .flat_map(|(index, facet)| {
                std::iter::once((index, None))
                    .chain((0..facet.options.len()).map(move |option| (index, Some(option))))
            })
            .collect()
    }

    fn filter_key_press(&mut self, key: KeyEvent, action: Option<Action>) {
        let rows: Vec<(usize, usize)> = self
            .filter_rows()
            .into_iter()
            .filter_map(|(facet, option)| Some((facet, option?)))
            .collect();
        let Some(filtering) = &mut self.filtering else {
            return;
        };
        if rows.is_empty() {
            self.filtering = None;
            return;
        }
        let at = filtering.selected.min(rows.len() - 1);
        match action {
            Some(Action::Cancel | Action::Quit | Action::Filter) => self.filtering = None,
            Some(Action::Down) => filtering.selected = (at + 1) % rows.len(),
            Some(Action::Up) => filtering.selected = (at + rows.len() - 1) % rows.len(),
            Some(Action::ClearInput) => {
                if let Some(view) = &self.view {
                    let mut filter = view.filter.clone();
                    filter.facets.clear();
                    self.set_filter(filter);
                }
            }
            Some(Action::Confirm | Action::ToggleBranch) => self.toggle_option(rows[at]),
            _ if key.code == KeyCode::Char(' ') => self.toggle_option(rows[at]),
            _ => {}
        }
    }

    fn toggle_option(&mut self, (facet, option): (usize, usize)) {
        let Some(view) = &self.view else {
            return;
        };
        let facets = view.facets();
        let (Some(facet), mut filter) = (facets.get(facet), view.filter.clone()) else {
            return;
        };
        let Some((value, _)) = facet.options.get(option) else {
            return;
        };
        let picked = filter.facets.entry(facet.id.clone()).or_default();
        match picked.iter().position(|known| known == value) {
            Some(index) => {
                picked.remove(index);
            }
            None => picked.push(value.clone()),
        }
        filter.facets.retain(|_, picked| !picked.is_empty());
        self.set_filter(filter);
    }

    /// Opens the next or previous `nav` entry.
    fn next_nav(&mut self, forward: bool) -> Outcome {
        if self.navs.is_empty() {
            return Outcome::Stay;
        }
        let at = self
            .shown
            .as_ref()
            .and_then(|shown| {
                self.navs.iter().position(|nav| {
                    nav.plugin == shown.plugin && nav.on["page"] == shown.page.as_str()
                })
            })
            .unwrap_or(0);
        let count = self.navs.len();
        let next = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        let nav = self.navs[next].clone();
        self.run_nav(&nav)
    }

    fn run_nav(&mut self, nav: &Nav) -> Outcome {
        match plugin_page::on(&nav.on) {
            Some(On::Action) => {
                self.call(&nav.plugin, json!({"plugin": nav.plugin, "node": nav.id}));
                Outcome::Stay
            }
            Some(on) => self.follow(&nav.plugin, on, &nav.id, None),
            None => Outcome::Stay,
        }
    }

    fn activate(&mut self) -> Outcome {
        let Some(act) = self.view.as_mut().and_then(View::activate) else {
            return Outcome::Stay;
        };
        self.run(act)
    }

    fn run(&mut self, act: Act) -> Outcome {
        let Some(plugin) = self.shown.as_ref().map(|shown| shown.plugin.clone()) else {
            return Outcome::Stay;
        };
        match act {
            Act::Open(_) => self.act(Action::Confirm),
            Act::Follow(on, node, item) => self.follow(&plugin, on, &node, item),
            Act::Confirm(question, on, node) => {
                self.confirm = Some((question, on, node));
                Outcome::Stay
            }
        }
    }

    /// Follows a node's `on`: a page, an app page, a plugin action, or a
    /// filter.
    fn follow(&mut self, plugin: &str, on: On, node: &str, item: Option<usize>) -> Outcome {
        match on {
            On::Page(page) => {
                self.show(plugin, &page);
                Outcome::Stay
            }
            On::Filter(facets) => {
                if let Some(view) = &mut self.view {
                    view.pick(&facets);
                    let filter = view.filter.clone();
                    self.set_filter(filter);
                }
                Outcome::Stay
            }
            On::Action => {
                let mut params = json!({"plugin": plugin, "node": node});
                if let Some(shown) = &self.shown {
                    params["page"] = json!(shown.page);
                }
                if let Some(item) = item {
                    params["item"] = json!(item);
                }
                self.call(plugin, params);
                Outcome::Stay
            }
            On::Navigate(route) => match route {
                Route::NewAgent(project) => Outcome::NewAgent(project),
                Route::Schedules => Outcome::Schedules,
                Route::Schedule(id) => Outcome::Open(Entry::Schedule(id)),
                Route::Tasks => Outcome::Tasks,
                Route::Task(id) => Outcome::Open(Entry::Task(id)),
                Route::Project { name, .. } => Outcome::Project(name),
                Route::Home => {
                    self.open_home();
                    Outcome::Stay
                }
            },
        }
    }

    fn call(&mut self, _plugin: &str, params: Value) {
        let worker = self.worker.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(worker.call("ui_call", params));
        });
        self.calls.push(receiver);
    }

    fn open_menu(&mut self, at: Option<(u16, u16)>) {
        let Some(agent) = self.chosen() else {
            self.status = Some(("Select an agent for its actions.".into(), true));
            return;
        };
        let mut items: Vec<(Item, String, bool)> = menu_items(&agent.state)
            .into_iter()
            .map(|(action, label, enabled)| (Item::Own(action), label.to_owned(), enabled))
            .collect();
        let node = self.view.as_ref().and_then(|view| view.node(&agent.key));
        for (index, action) in node
            .map(|node| list(&node["actions"]))
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(on) = plugin_page::on(&action["on"]) {
                items.push((
                    Item::Plugin(index, on),
                    text(&action["label"]).to_owned(),
                    true,
                ));
            }
        }
        let selected = items
            .iter()
            .position(|(item, _, _)| *item == Item::Own(Action::Confirm))
            .unwrap_or_default();
        self.menu = Some(Menu {
            key: agent.key,
            items,
            selected,
            at,
        });
    }

    /// Arrows move between the items that can act, Enter picks one, each
    /// item's own key picks it, and Esc closes the menu.
    fn menu_key(&mut self, action: Option<Action>) -> Outcome {
        let Some(menu) = &mut self.menu else {
            return Outcome::Stay;
        };
        let count = menu.items.len();
        let can = |index: usize| menu.items[index].2;
        let step = |from: usize, forward: bool| {
            (1..=count)
                .map(|offset| {
                    if forward {
                        (from + offset) % count
                    } else {
                        (from + count - offset) % count
                    }
                })
                .find(|index| can(*index))
                .unwrap_or(from)
        };
        match action {
            Some(Action::Cancel | Action::Quit | Action::Actions) => self.menu = None,
            Some(Action::Down | Action::NextProject) => menu.selected = step(menu.selected, true),
            Some(Action::Up | Action::PreviousProject) => {
                menu.selected = step(menu.selected, false)
            }
            Some(Action::Confirm) => {
                let picked = menu.items[menu.selected.min(count - 1)].0.clone();
                return self.pick(picked);
            }
            Some(action)
                if menu
                    .items
                    .iter()
                    .any(|(item, _, enabled)| *item == Item::Own(action) && *enabled) =>
            {
                return self.pick(Item::Own(action));
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn pick(&mut self, item: Item) -> Outcome {
        let key = self.menu.take().map(|menu| menu.key);
        match item {
            Item::Own(action) => self.act(action),
            Item::Plugin(index, on) => {
                let plugin = self.shown.as_ref().map(|shown| shown.plugin.clone());
                match (plugin, key) {
                    (Some(plugin), Some(key)) => self.follow(&plugin, on, &key, Some(index)),
                    _ => Outcome::Stay,
                }
            }
        }
    }

    /// What a card's keys do: open, message, interrupt, the project's
    /// colour, and the tree's stop, close, rename, schedule, and mute.
    fn act(&mut self, action: Action) -> Outcome {
        let Some(agent) = self.chosen() else {
            self.status = Some(("Select an agent first.".into(), true));
            return Outcome::Stay;
        };
        if agent.state == "exited"
            && !matches!(
                action,
                Action::Confirm | Action::ProjectColor | Action::Close
            )
        {
            self.status = Some((
                format!("{} has ended; open it to restore it.", agent.title),
                true,
            ));
            return Outcome::Stay;
        }
        match action {
            Action::Prompt => {
                self.prompt = Some(Prompt {
                    process_key: agent.process_key,
                    pid: agent.pid,
                    title: agent.title,
                    text: String::new(),
                    sending: None,
                })
            }
            Action::Interrupt => self.interrupt(agent),
            Action::ProjectColor => {
                let current = self
                    .colors
                    .get(&(agent.project.clone(), agent.person.clone()))
                    .copied()
                    .unwrap_or(0);
                self.picker = Some(Picker {
                    project: agent.project,
                    person: agent.person,
                    current,
                    selected: current,
                });
            }
            Action::Stop | Action::Close | Action::Rename | Action::Schedule | Action::Mute => {
                if let Some(entry) = self.entry() {
                    return Outcome::Act(action, entry);
                }
            }
            Action::Confirm => {
                if let Some(entry) = self.entry() {
                    return Outcome::Open(entry);
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn interrupt(&mut self, agent: Chosen) {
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

    /// Arrows move between the colours, a row of six up or down; Enter
    /// gives the project the chosen one through `canvas_color`.
    fn picker_key(&mut self, action: Option<Action>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let step = |by: i32| (i32::from(picker.selected) + by).rem_euclid(12) as u8;
        let row = i32::from(SWATCH_ROW);
        picker.selected = match action {
            Some(Action::Collapse | Action::PreviousProject) => step(-1),
            Some(Action::Expand | Action::NextProject) => step(1),
            Some(Action::Up) => step(-row),
            Some(Action::Down) => step(row),
            Some(Action::Confirm) => return self.apply_color(),
            Some(Action::Cancel | Action::Quit | Action::ProjectColor) => {
                self.picker = None;
                return;
            }
            _ => return,
        };
    }

    fn apply_color(&mut self) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if picker.selected == picker.current {
            return;
        }
        let mut arguments = json!({"project": picker.project, "color": picker.selected});
        if let Some(person) = &picker.person {
            arguments["person"] = json!(person);
        }
        // Shown at once; the reader's next colours confirm it.
        self.colors
            .insert((picker.project, picker.person), picker.selected);
        let worker = self.worker.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(
                worker
                    .call("canvas_color", arguments)
                    .map(|_| json!({}))
                    .map_err(|error| format!("The color was not saved: {error}")),
            );
        });
        self.calls.push(receiver);
        let _ = self.refresh.try_send(());
    }

    /// A click takes the focus and opens what it lands on; a right-click on
    /// a card opens its actions there; the wheel moves the focus.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent, icons: &IconSet) -> Outcome {
        if self.help || self.prompt.is_some() || self.picker.is_some() || self.confirm.is_some() {
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            let rows = self.menu_area.get();
            let position = Position::new(mouse.column, mouse.row);
            if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                if rows.contains(position) {
                    let index = usize::from(mouse.row - rows.y);
                    let picked = self
                        .menu
                        .as_ref()
                        .and_then(|menu| menu.items.get(index))
                        .filter(|(_, _, enabled)| *enabled)
                        .map(|(item, _, _)| item.clone());
                    if let Some(picked) = picked {
                        return self.pick(picked);
                    }
                } else {
                    self.menu = None;
                }
            }
            return Outcome::Stay;
        }
        match mouse.kind {
            MouseEventKind::Down(button) => {
                let before = self.focus();
                let Some(view) = &mut self.view else {
                    return Outcome::Stay;
                };
                let Some(hit) = view.click(mouse.column, mouse.row) else {
                    return Outcome::Stay;
                };
                let is_card = view.agent(&hit).is_some();
                if button == MouseButton::Right {
                    if is_card {
                        self.open_menu(Some((mouse.column, mouse.row)));
                    }
                    return Outcome::Stay;
                }
                // A card opens on a second click; anything else at once.
                if !is_card || before.as_deref() == Some(hit.as_str()) {
                    return self.activate();
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let direction = if mouse.kind == MouseEventKind::ScrollDown {
                    Direction::Down
                } else {
                    Direction::Up
                };
                self.with_view(icons, |view, look| view.step(direction, look));
            }
            _ => {}
        }
        Outcome::Stay
    }

    // MARK: Drawing

    /// Once drawn, selects the page's first card or notice while nothing is
    /// selected.
    pub(crate) fn settle(&mut self) {
        if let Some(view) = self.view.as_mut() {
            view.settle();
        }
    }

    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        keys: &Keys,
        icons: &IconSet,
        status: Option<(&str, bool)>,
    ) {
        let area = frame.area();
        let [tabs, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(self.navs.len() > 1)),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);
        self.draw_navs(frame, tabs);
        let body = body.inner(Margin::new(1, 0));
        self.page_area.set(body);
        let answered = self.answered_keys();
        match &self.view {
            Some(view) => view.draw(frame, body, &self.look(icons, &answered)),
            None => {
                let words = if !self.read {
                    "Reading the overview…".to_owned()
                } else if let Some(error) = &self.error {
                    error.clone()
                } else if self.gone {
                    "This page is no longer offered; its plugin stopped.".to_owned()
                } else if self.shown.is_none() {
                    "No plugin offers an overview: turn on [plugins.dashboard].".to_owned()
                } else {
                    "Reading the page…".to_owned()
                };
                frame.render_widget(
                    Paragraph::new(Line::styled(words, Style::default().fg(MUTED))),
                    body,
                );
            }
        }
        // The status, else the keys.
        let own = self
            .status
            .as_ref()
            .map(|(text, error)| (text.as_str(), *error));
        let line = match own.or(status) {
            Some((text, error)) => Line::styled(
                text.to_owned(),
                Style::default().fg(if error { RED } else { FG }),
            ),
            None => dialog::action_hints(keys, &self.hints()),
        };
        frame.render_widget(Paragraph::new(line), footer.inner(Margin::new(1, 0)));
        if let Some(prompt) = &self.prompt {
            draw_prompt(frame, keys, body, prompt);
        }
        if let Some(menu) = &self.menu {
            let title = self.chosen().map(|agent| agent.title).unwrap_or_default();
            self.menu_area.set(draw_menu(frame, keys, menu, &title));
        }
        if let Some(picker) = &self.picker {
            draw_picker(frame, keys, picker);
        }
        if self.filtering.is_some() {
            self.draw_filter(frame, keys);
        }
        if let Some((question, _, _)) = &self.confirm {
            dialog::confirm(frame, keys, question, "", 0);
        }
        if self.help {
            draw_help(frame, keys);
        }
    }

    fn hints(&self) -> Vec<(Action, &'static str)> {
        let mut hints = vec![(Action::Confirm, "open"), (Action::Search, "search")];
        if self
            .view
            .as_ref()
            .is_some_and(|view| !view.facets().is_empty())
        {
            hints.push((Action::Filter, "filter"));
        }
        if self.chosen().is_some() {
            hints.extend([(Action::Prompt, "message"), (Action::Actions, "actions")]);
        }
        if self.navs.len() > 1 {
            hints.push((Action::NextProject, "next page"));
        }
        hints.extend([(Action::Help, "keys"), (Action::Cancel, "back")]);
        hints
    }

    fn draw_navs(&self, frame: &mut Frame, area: Rect) {
        if area.is_empty() {
            return;
        }
        let mut spans = vec![Span::raw(" ")];
        for nav in &self.navs {
            let current = self.shown.as_ref().is_some_and(|shown| {
                shown.plugin == nav.plugin && nav.on["page"] == shown.page.as_str()
            });
            let badge = nav
                .badge
                .filter(|badge| *badge > 0)
                .map(|badge| format!(" {badge}"))
                .unwrap_or_default();
            let style = if current {
                Style::default().fg(BLUE).bold().underlined()
            } else {
                Style::default().fg(MUTED)
            };
            spans.push(Span::styled(format!(" {}{badge} ", nav.label), style));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn draw_filter(&self, frame: &mut Frame, keys: &Keys) {
        let Some(view) = &self.view else {
            return;
        };
        let facets = view.facets();
        let rows = self.filter_rows();
        let selected = self
            .filtering
            .as_ref()
            .map_or(0, |filtering| filtering.selected);
        let mut option_index = 0;
        let mut lines = Vec::new();
        for (facet, option) in &rows {
            let facet = &facets[*facet];
            match option {
                None => {
                    if !lines.is_empty() {
                        lines.push(Line::default());
                    }
                    lines.push(Line::styled(
                        facet.label.clone(),
                        Style::default().fg(FG).bold(),
                    ));
                }
                Some(option) => {
                    let (value, label) = &facet.options[*option];
                    let picked = view
                        .filter
                        .facets
                        .get(&facet.id)
                        .is_some_and(|picked| picked.contains(value));
                    let active = option_index == selected;
                    option_index += 1;
                    let line = Line::from(vec![
                        Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                        Span::styled(
                            if picked { "[x] " } else { "[ ] " },
                            Style::default().fg(if picked { BLUE } else { MUTED }),
                        ),
                        Span::styled(label.clone(), Style::default().fg(FG)),
                    ]);
                    lines.push(if active {
                        line.style(Style::default().bg(SURFACE))
                    } else {
                        line
                    });
                }
            }
        }
        let screen = frame.area();
        let height = (lines.len() as u16 + 4).min(screen.height);
        let inner = dialog::modal(frame, "Filter", dialog::width_for(screen.width, 48), height);
        let [list, hints] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        // Keeps the chosen option in view.
        let line = lines
            .iter()
            .position(|line| line.style.bg == Some(SURFACE))
            .unwrap_or(0) as u16;
        let scroll = line.saturating_sub(list.height.saturating_sub(1));
        frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list);
        frame.render_widget(
            Paragraph::new(dialog::hints(&[
                (keys.label(Action::Confirm), "pick"),
                (keys.label(Action::ClearInput), "clear all"),
                (keys.label(Action::Cancel), "done"),
            ])),
            hints,
        );
    }
}

/// An agent's PID, or a machine agent's handle, as the tree lists it.
fn agent_pid(agent: &Value) -> u32 {
    if agent["machine"].is_object() {
        crate::machines_ui::handle(text(&agent["process_key"]))
    } else {
        agent["pid"].as_u64().unwrap_or_default() as u32
    }
}

/// This connection's handle for a live agent, by its process.
fn handle(worker: &Worker, process: &str, pid: u32) -> Result<String, String> {
    let listed = worker.call("list_agents", json!({}))?;
    list(&listed["agents"])
        .iter()
        .find(|agent| agent["process_key"] == process && agent["pid"] == pid)
        .and_then(|agent| agent["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| "That agent is gone.".to_owned())
}

/// What the focused card can be answered with here: one question's
/// options, picked at once, or an approval's two answers.
fn read_answers(worker: &Worker, agent: &Chosen) -> Result<Answers, String> {
    let id = handle(worker, &agent.process_key, agent.pid)?;
    if agent.state == "approval" {
        let read = worker.call("read_agent_approval", json!({"id": id}))?;
        let approval = &read["approval"];
        return match approval["id"].as_str() {
            Some(approval_id) => Ok(Answers::Approval {
                approval: approval_id.to_owned(),
                tool: text(&approval["tool"]).to_owned(),
            }),
            None => Ok(Answers::Elsewhere),
        };
    }
    let read = worker.call("read_agent_question", json!({"id": id}))?;
    let question = &read["question"];
    let items = list(&question["questions"]);
    match items {
        [item] if item["multi"] != true && !list(&item["options"]).is_empty() => {
            Ok(Answers::Question {
                question: text(&question["id"]).to_owned(),
                item: text(&item["id"]).to_owned(),
                options: list(&item["options"])
                    .iter()
                    .take(9)
                    .map(|option| text(&option["label"]).to_owned())
                    .collect(),
            })
        }
        _ => Ok(Answers::Elsewhere),
    }
}

/// Sends the `n`th answer: once, never again when unconfirmed.
fn send_answer(
    worker: &Worker,
    agent: &Chosen,
    answers: &Answers,
    n: usize,
) -> Result<String, String> {
    let id = handle(worker, &agent.process_key, agent.pid)
        .map_err(|error| format!("Nothing was sent: {error}"))?;
    let unconfirmed = |error: String| {
        format!(
            "The worker did not confirm the answer, so it may have arrived; it was not sent again: {error}"
        )
    };
    match answers {
        Answers::Question {
            question,
            item,
            options,
        } => {
            let reply = worker
                .call(
                    "answer_agent_question",
                    json!({"id": id, "question_id": question,
                        "answers": [{"id": item, "selected_options": [options[n]]}]}),
                )
                .map_err(unconfirmed)?;
            if reply["submitted"] == true {
                Ok(format!("Answered {}: {}.", agent.title, options[n]))
            } else {
                Err(format!(
                    "{} no longer asks that; nothing was sent.",
                    agent.title
                ))
            }
        }
        Answers::Approval { approval, .. } => {
            let allow = n == 0;
            let reply = worker
                .call(
                    "answer_agent_approval",
                    json!({"id": id, "approval_id": approval, "allow": allow}),
                )
                .map_err(unconfirmed)?;
            if reply["answered"] == true {
                Ok(if allow {
                    format!("Approved for {}.", agent.title)
                } else {
                    format!("Denied for {}.", agent.title)
                })
            } else {
                Err(format!("{} no longer waits on that approval.", agent.title))
            }
        }
        Answers::Elsewhere => Err("Open it to answer.".into()),
    }
}

fn deliver(
    worker: &Worker,
    process: &str,
    pid: u32,
    title: &str,
    text: &str,
) -> Result<String, (String, bool)> {
    let id = handle(worker, process, pid)
        .map_err(|_| (format!("{title} is gone; nothing was sent."), true))?;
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

/// The page as `ui_page` answers: patches since `held`, applied to it, or
/// the whole page. `None` once the page is gone.
fn page_from(reply: Result<Value, String>, held: Option<&Page>) -> Result<Option<Page>, String> {
    let reply = match reply {
        Ok(reply) => reply,
        Err(error) if error.contains("ui_page_unknown") => return Ok(None),
        Err(error) => return Err(error),
    };
    if let (Some(patches), Some(held)) = (reply["patches"].as_array(), held) {
        let mut page = held.clone();
        for patch in patches {
            let patch: Patch =
                serde_json::from_value(patch.clone()).map_err(|error| error.to_string())?;
            muxscope_kit::ui::apply(&mut page, &patch);
        }
        if let Some(rev) = reply["rev"].as_u64() {
            page.rev = rev;
        }
        return Ok(Some(page));
    }
    serde_json::from_value(reply)
        .map(Some)
        .map_err(|error| format!("The page did not read: {error}"))
}

/// Reads the contributions, the wanted page, the colours, and who manages
/// whom at once, then again on each change: the page on its plugin's `ui`
/// event, at once; the rest at most once a second.
fn watch(
    socket: &Path,
    sender: &mpsc::SyncSender<Read>,
    refresh: &mpsc::Receiver<()>,
    wanted: &Mutex<Option<Shown>>,
    stop: &AtomicBool,
    wake: Option<&mpsc::SyncSender<()>>,
) {
    use muxscope_protocol::{Event, Topic};
    let mut watcher: Option<crate::server::Server> = None;
    let mut held: Option<(Shown, Page)> = None;
    let (mut contributions, mut page, mut colors, mut teams) = (true, true, true, true);
    let mut last_teams = Instant::now() - Duration::from_secs(10);
    while !stop.load(Ordering::Acquire) {
        if watcher.as_ref().is_none_or(crate::server::Server::closed) {
            match crate::server::watch(
                socket,
                &[
                    Topic::Ui,
                    Topic::Agents,
                    Topic::History,
                    Topic::Teams,
                    Topic::Canvas,
                    Topic::Resync,
                ],
            ) {
                Ok(connection) => {
                    watcher = Some(connection);
                    (contributions, page, colors, teams) = (true, true, true, true);
                    held = None;
                }
                Err(error) => {
                    let _ = sender.send(Read {
                        error: Some(format!("{error:#}")),
                        ..Read::default()
                    });
                    if let Some(wake) = wake {
                        let _ = wake.try_send(());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
        }
        let Some(connection) = watcher.as_ref() else {
            continue;
        };
        let call = |method: &str, params: Value| {
            connection
                .call(method, params)
                .map_err(|error| format!("{error:#}"))
        };
        let mut read = Read::default();
        let shown = wanted.lock().unwrap().clone();
        if held.as_ref().map(|(at, _)| at) != shown.as_ref() {
            held = None;
            page = true;
        }
        if contributions {
            contributions = false;
            match call("ui_contributions", json!({})) {
                Ok(listed) => read.contributions = Some(listed),
                Err(error) => read.error = Some(error),
            }
        }
        if page && let Some(shown) = &shown {
            page = false;
            let mut params = json!({"plugin": shown.plugin, "page": shown.page});
            if let Some((_, page)) = &held {
                params["since"] = json!(page.rev);
            }
            let result = page_from(call("ui_page", params), held.as_ref().map(|(_, page)| page));
            held = match &result {
                Ok(Some(page)) => Some((shown.clone(), page.clone())),
                _ => None,
            };
            read.page = Some((shown.clone(), result));
        }
        if colors {
            colors = false;
            read.colors = call("project_colors", json!({})).ok();
        }
        if teams && last_teams.elapsed() >= Duration::from_secs(1) {
            teams = false;
            last_teams = Instant::now();
            read.teams = roster(&call);
        }
        let sent = read.contributions.is_some()
            || read.page.is_some()
            || read.colors.is_some()
            || read.teams.is_some()
            || read.error.is_some();
        if sent {
            if sender.send(read).is_err() {
                return;
            }
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        }
        // Waits for a change.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                // The clock-driven parts: who manages whom, and the colours.
                (teams, colors) = (true, true);
                break;
            }
            if refresh.try_recv().is_ok() {
                (page, colors) = (true, true);
                break;
            }
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(Event::Ui { plugin })) => {
                    contributions = true;
                    if shown.as_ref().is_some_and(|shown| shown.plugin == plugin) {
                        page = true;
                    }
                    break;
                }
                Ok(Some(Event::Canvas)) => {
                    colors = true;
                    break;
                }
                Ok(Some(Event::Resync)) => {
                    (contributions, page, colors, teams) = (true, true, true, true);
                    held = None;
                    break;
                }
                Ok(Some(_)) => {
                    teams = true;
                    if last_teams.elapsed() >= Duration::from_secs(1) {
                        break;
                    }
                }
                Ok(None) => {
                    if teams && last_teams.elapsed() >= Duration::from_secs(1) {
                        break;
                    }
                }
                Err(_) => {
                    watcher = None;
                    break;
                }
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

/// A card's actions menu in the dialogs' look: the agent's name over its
/// items, each with its configured key, those that cannot act dimmed; at a
/// right-click, else in the middle. Returns where its rows are.
fn draw_menu(frame: &mut Frame, keys: &Keys, menu: &Menu, title: &str) -> Rect {
    let shortcuts: Vec<String> = menu
        .items
        .iter()
        .map(|(item, _, _)| match item {
            Item::Own(action) => keys.label(*action),
            Item::Plugin(..) => String::new(),
        })
        .collect();
    let label_width = menu
        .items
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
    let fitted = label_width + key_width + 7;
    let width = (fitted.max((dialog::width(title) + 6).min(48)) as u16).min(screen.width);
    let height = (menu.items.len() as u16 + 2).min(screen.height);
    let (x, y) = match menu.at {
        Some((column, row)) => (
            if column + width <= screen.right() {
                column
            } else {
                (column + 1).saturating_sub(width)
            },
            if row + height <= screen.bottom() {
                row
            } else {
                (row + 1).saturating_sub(height)
            },
        ),
        None => (
            screen.x + screen.width.saturating_sub(width) / 2,
            screen.y + screen.height.saturating_sub(height) / 2,
        ),
    };
    let rect = Rect::new(x, y, width, height).intersection(screen);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BLUE))
        .title(Span::styled(
            format!(
                " {} ",
                dialog::head(
                    &dialog::one_line(title),
                    usize::from(width.saturating_sub(4))
                )
            ),
            Style::default().fg(BLUE).bold(),
        ))
        .style(Style::default().bg(dialog::BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let lines: Vec<Line> = menu
        .items
        .iter()
        .enumerate()
        .map(|(index, (item, label, enabled))| {
            let key = &shortcuts[index];
            let color = if !enabled {
                MUTED
            } else if matches!(item, Item::Own(Action::Stop | Action::Close)) {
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
                Span::styled(label.clone(), Style::default().fg(color)),
                Span::raw(" ".repeat(gap)),
                Span::styled(key.clone(), Style::default().fg(BLUE).bold()),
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

/// A project's colour picker: the 12 colours, two rows of six in hue
/// order, the chosen one boxed and the project's colour now marked ●.
fn draw_picker(frame: &mut Frame, keys: &Keys, picker: &Picker) {
    let screen = frame.area();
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
    let height = 11.min(screen.height);
    let inner = dialog::modal_colored(
        frame,
        &title,
        width,
        height,
        plugin_page::project_color(picker.selected),
    );
    let (x0, y0) = (inner.x + inner.width.saturating_sub(grid) / 2, inner.y + 1);
    for color in 0..12u8 {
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
        if color == picker.selected {
            frame.render_widget(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(FG).bold()),
                area,
            );
        }
        let shade = plugin_page::project_color(color);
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
                ("←→↑↓".to_owned(), "choose"),
                (keys.label(Action::Confirm), "apply"),
                (keys.label(Action::Cancel), "cancel"),
            ])),
            hints,
        );
    }
}

/// The page's keys, from the configuration.
fn draw_help(frame: &mut Frame, keys: &Keys) {
    let mut rows: Vec<(String, &str)> = vec![
        (
            [Action::Up, Action::Down, Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "Move along a lane's cards and between lanes, or to what lies that way",
        ),
        (
            keys.label(Action::Confirm),
            "Open the selected agent's pane, restore an ended one, or follow what is selected",
        ),
        (
            "1-9".to_owned(),
            "Answer the selected card's question or approval",
        ),
        (keys.label(Action::Search), "Search the page; Esc clears it"),
        (
            keys.label(Action::NextProject),
            "The next of the plugins' pages",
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
        (keys.label(Action::Mute), "Mute or unmute it"),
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
        "Mouse: click selects and opens, a second click opens a card; right-click a card for its actions; the wheel moves the selection.",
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

#[cfg(test)]
mod tests;
