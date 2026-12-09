//! The plugins' pages in the chooser: the overview (`w`, or `--overview`
//! from the terminals' key) is the `nav` page a plugin makes home, the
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
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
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
use vendetta_kit::{
    diffs::{self, Draft},
    page_marks,
    ui::{Filter, Page, Patch},
};
use vendetta_protocol::secrets::{Scope, SecretRequest};
use vendetta_ui_common::icons::IconSet;
use vendetta_ui_common::team;

/// A card answered here stays hidden while the page still asks for its
/// answers, this long at most.
const RESTORE: Duration = Duration::from_secs(8);

/// A card whose secrets request changed takes no number key this long, so a
/// press meant for what was there never answers what just came.
const HOLD: Duration = Duration::from_secs(1);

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
    /// The launch dialog, in this project, its first message this draft.
    NewAgent {
        project: Option<String>,
        draft: Option<String>,
    },
    Schedules,
    Tasks,
    /// A project in the tree, and its `vendetta.toml` when it waits on you.
    Project(String),
}

/// A `nav` contribution: a plugin's entry beside the overview.
#[derive(Clone, Debug, PartialEq)]
struct Nav {
    plugin: String,
    id: String,
    label: String,
    badge: Option<u64>,
    /// A figure drawn after the label in place of the badge, and its tone.
    status: Option<(String, Option<String>)>,
    home: bool,
    on: Value,
}

/// A `nav` entry's `status`: its text, at most 12 characters, and its tone.
fn status(entry: &Value) -> Option<(String, Option<String>)> {
    let words: String = dialog::one_line(text(&entry["status"]["text"]))
        .chars()
        .take(12)
        .collect();
    (!words.trim().is_empty()).then(|| (words, entry["status"]["tone"].as_str().map(str::to_owned)))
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
            status: status(entry),
            home: entry["home"] == true,
            on: entry["on"].clone(),
        })
        .collect()
}

/// The chooser's own Settings page, by this plugin name: the `settings`
/// contributions, each a row opening its page.
const SETTINGS: &str = "";

/// The `settings` contributions with a page, by `order`, as the Settings tab.
fn settings(listed: &Value) -> Vec<Nav> {
    let mut entries: Vec<(i64, Nav)> = list(&listed["contributions"])
        .iter()
        .filter(|entry| entry["slot"] == "settings")
        .filter(|entry| {
            entry["modes"]
                .as_array()
                .is_none_or(|modes| modes.iter().any(|mode| mode == "advanced"))
        })
        .filter(|entry| entry["on"]["page"].is_string())
        .map(|entry| {
            (
                entry["order"].as_i64().unwrap_or_default(),
                Nav {
                    plugin: text(&entry["plugin"]).to_owned(),
                    id: text(&entry["id"]).to_owned(),
                    label: text(&entry["label"]).to_owned(),
                    badge: entry["badge"].as_u64(),
                    status: None,
                    home: false,
                    on: entry["on"].clone(),
                },
            )
        })
        .collect();
    entries.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.id.cmp(&y.id)));
    entries.into_iter().map(|(_, nav)| nav).collect()
}

/// The Settings tab: after the plugins' pages, its badge what waits there.
fn settings_nav(entries: &[Nav]) -> Nav {
    Nav {
        plugin: SETTINGS.into(),
        id: "settings".into(),
        label: "Settings".into(),
        badge: Some(entries.iter().filter_map(|entry| entry.badge).sum()),
        status: None,
        home: false,
        on: json!({"page": "settings"}),
    }
}

/// The Settings page: the open secret requests, when any wait, then a row
/// per contribution, its badge beside it.
fn settings_page(entries: &[Nav], requests: usize) -> Page {
    let mut nodes = serde_json::Map::new();
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "entries"]}),
    );
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Settings"}),
    );
    let keys: Vec<String> = (0..entries.len())
        .map(|at| format!("settings:{at}"))
        .collect();
    let mut children = keys.clone();
    if requests > 0 {
        children.insert(0, "requests".into());
        nodes.insert(
            "requests".into(),
            json!({"kind": "row", "label": "Secret requests", "spans": [
                {"text": "Secret requests"}, {"text": requests.to_string(), "tone": "ask"}],
                "on": {"page": "requests"}}),
        );
    }
    nodes.insert(
        "entries".into(),
        json!({"kind": "list", "children": children, "empty": "No plugin offers settings"}),
    );
    for (key, entry) in keys.iter().zip(entries) {
        // The label leads, as a document's row puts its first part; the
        // badge follows it.
        let mut spans = vec![json!({"text": entry.label})];
        // Another plugin's entry says whose it is: only the worker's own
        // pages change Vendetta's settings.
        if entry.plugin != "vendetta" {
            spans.push(json!({"text": format!("from {}", entry.plugin), "faint": true}));
        }
        spans.extend(
            entry
                .badge
                .filter(|badge| *badge > 0)
                .map(|badge| json!({"text": badge.to_string(), "tone": "ask"})),
        );
        nodes.insert(
            key.clone(),
            json!({"kind": "row", "label": entry.label, "spans": spans, "on": entry.on}),
        );
    }
    Page {
        rev: 0,
        title: "Settings".into(),
        root: "top".into(),
        nodes: serde_json::from_value(Value::Object(nodes)).unwrap_or_default(),
    }
}

/// A plugin call on its way: whose, the switch it flips, and its answer.
type Call = (
    String,
    Option<String>,
    mpsc::Receiver<Result<Value, String>>,
);

/// The notice that secret requests wait, as a tab after the others.
fn requests_nav(count: usize) -> Nav {
    let plural = if count == 1 { "" } else { "s" };
    Nav {
        plugin: SETTINGS.into(),
        id: "requests".into(),
        label: format!("{count} secret request{plural}"),
        badge: None,
        status: None,
        home: false,
        on: json!({"page": "requests"}),
    }
}

/// Every open secret request, a card per asking agent as the overview draws
/// it, whether or not the overview shows that agent.
fn requests_page(requests: &[SecretRequest]) -> Page {
    let mut nodes = serde_json::Map::new();
    let mut keys: Vec<String> = Vec::new();
    for request in requests {
        let vendetta_protocol::secrets::Actor::Agent(agent) = &request.requester else {
            continue;
        };
        let key = format!("request:{}", agent.conversation_key);
        if keys.contains(&key) {
            continue;
        }
        nodes.insert(
            key.clone(),
            json!({"kind": "agent", "agent": {
                "title": agent.title, "project": agent.project, "provider": agent.provider,
                "state": "running", "conversation_key": agent.conversation_key,
                "updated_ms": request.at_ms}}),
        );
        keys.push(key);
    }
    // One lane, so its cards draw and answer as the overview's do.
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "lanes"]}),
    );
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Secret requests",
            "subtitle": "Each agent's oldest; answer by number as on its card"}),
    );
    nodes.insert(
        "lanes".into(),
        json!({"kind": "lanes", "open": "requests", "children": ["requests"]}),
    );
    nodes.insert(
        "requests".into(),
        json!({"kind": "lane", "id": "requests", "title": "Asking for a secret",
            "state": "question", "tone": "ask", "count": "visible",
            "empty": "No agent asks for a secret", "children": keys}),
    );
    Page {
        rev: 0,
        title: "Secret requests".into(),
        root: "top".into(),
        nodes: serde_json::from_value(Value::Object(nodes)).unwrap_or_default(),
    }
}

/// An `ask` waiting for the owner: on which node and action, and the
/// choice selected.
struct Asking {
    plugin: String,
    page: Option<String>,
    node: String,
    item: Option<usize>,
    ask: plugin_page::Ask,
    /// None while the first choice is destructive, so Enter alone does it
    /// nothing.
    selected: Option<usize>,
    /// The field being typed into; none once on the choices.
    typing: Option<usize>,
    /// The node as the owner was asked about it: a change closes the ask.
    was: Value,
}

/// A `chat_menu` contribution: a plugin's item in an agent's actions, for
/// live agents, ended ones, or both.
#[derive(Clone, Debug, PartialEq)]
struct ChatItem {
    plugin: String,
    id: String,
    label: String,
    live: Option<bool>,
}

fn chat_items(listed: &Value) -> Vec<ChatItem> {
    listed["contributions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["slot"] == "chat_menu")
        .filter(|entry| {
            entry["modes"]
                .as_array()
                .is_none_or(|modes| modes.iter().any(|mode| mode == "advanced"))
        })
        .filter(|entry| plugin_page::on(&entry["on"]).is_some())
        .map(|entry| ChatItem {
            plugin: text(&entry["plugin"]).to_owned(),
            id: text(&entry["id"]).to_owned(),
            label: text(&entry["label"]).to_owned(),
            live: entry["when"]["live"].as_bool(),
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
    /// The open secrets requests, oldest first.
    secrets: Option<Vec<SecretRequest>>,
    error: Option<String>,
}

/// The worker, which the screen's actions go through.
#[derive(Clone)]
enum Worker {
    Socket(PathBuf),
    /// Records calls instead, answering `list_agents` with its agents,
    /// `ui_page` with their `page`, and `bound_topics` with their `bound`
    /// chats by process.
    #[cfg(test)]
    Log(Arc<Mutex<Vec<(String, Value)>>>, Value),
}

impl Worker {
    /// Puts `text` on the terminal's clipboard; the test worker records it.
    fn copy(&self, text: &str) {
        match self {
            Self::Socket(_) => crate::clipboard::copy(text),
            #[cfg(test)]
            Self::Log(log, _) => log.lock().unwrap().push(("copy".into(), json!(text))),
        }
    }

    /// Opens a link with the system's opener; the test worker records it.
    fn open(&self, link: &str) -> bool {
        match self {
            Self::Socket(_) => links::open_link(link),
            #[cfg(test)]
            Self::Log(log, _) => {
                log.lock().unwrap().push(("open".into(), json!(link)));
                true
            }
        }
    }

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
                    "ui_page" => agents["page"].clone(),
                    "services" => agents["services"].clone(),
                    "service_call" => agents["bound"][text(&params["args"]["process_key"])].clone(),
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
                    "app_address" => agents["app_address"].clone(),
                    "secret_decide" => json!({"grant": "g1"}),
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
    conversation_key: String,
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
    /// A plugin's `chat_menu` item, by its place in the screen's list.
    Chat(usize),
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

/// The note of a mark being written: on a node, a line or range of its lines
/// or none (the node itself), new or a draft's.
struct Composer {
    node: String,
    line: Option<usize>,
    end_line: Option<usize>,
    draft: Option<usize>,
    /// Where it is, in words: its file and lines.
    place: String,
    text: String,
}

/// A page's marks on their way, with the owner's message.
struct Sending {
    shown: Shown,
    text: String,
    selected: usize,
    sending: Option<mpsc::Receiver<Result<String, (String, bool)>>>,
}

/// The most pages Esc goes back through.
const BACK: usize = 32;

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
    /// The plugin calls waiting: whose, the switch they flip, and their
    /// answer.
    calls: Vec<Call>,
    /// The `settings` contributions, the Settings tab's rows.
    settings: Vec<Nav>,
    /// The plugins' `nav` entries, before the chooser's own tabs.
    plugin_navs: Vec<Nav>,
    asking: Option<Asking>,
    /// Enter on an ask's multiline field: the chooser steps aside for the
    /// owner's editor on its text (`take_edit`, `edited`).
    edit_wanted: bool,
    /// The open secrets requests, each asking agent's oldest on its card.
    secrets: Vec<SecretRequest>,
    asks: HashMap<String, crate::secrets_ui::Ask>,
    /// A save's vault the owner picked here, by request.
    vaults: HashMap<String, String>,
    /// Requests answered here, hidden until the worker drops them.
    decided: HashMap<String, Instant>,
    deciding: Option<mpsc::Receiver<(String, Result<String, String>)>>,
    /// A save's vault being picked: the request, and its vaults.
    vault_menu: Option<(String, dialog::Menu<String>)>,
    /// Each card's request (none: its own answers) and when it last changed.
    changed: HashMap<String, (Option<String>, Instant)>,
    /// A request waiting for the owner to confirm Always.
    always: Option<String>,
    /// An ask being answered: its request, and what was typed, shown masked.
    typing_answer: Option<(String, zeroize::Zeroizing<String>)>,
    chat_items: Vec<ChatItem>,
    /// The pages opened from others, each as it was left, for Esc.
    back: Vec<(Shown, Option<View>)>,
    composer: Option<Composer>,
    sending: Option<Sending>,
    /// A page's draft on its way to an agent the owner picks.
    forward: Option<forward::Forward>,
    /// A chat's agent being found, from its topic.
    routing: Option<mpsc::Receiver<Result<Entry, String>>>,
    /// A page's link being had and opened: what to say once it is.
    linking: Option<mpsc::Receiver<(String, bool)>>,
    /// The key that opens a row's chat, as configured, for what the line says.
    chat_key_label: String,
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
    /// The plugins' contributions, for their pages' letters.
    contributions: Vec<Value>,
    /// `g` was pressed: the next letter opens its page.
    going: bool,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Screen {
    pub(crate) fn new(
        terminals: crate::terminal::Terminals,
        standalone: bool,
        wake: Option<mpsc::SyncSender<()>>,
    ) -> Self {
        let socket = terminals.socket().to_path_buf();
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
            settings: Vec::new(),
            plugin_navs: Vec::new(),
            asking: None,
            edit_wanted: false,
            secrets: Vec::new(),
            asks: HashMap::new(),
            vaults: HashMap::new(),
            decided: HashMap::new(),
            deciding: None,
            vault_menu: None,
            changed: HashMap::new(),
            always: None,
            typing_answer: None,
            chat_items: Vec::new(),
            back: Vec::new(),
            composer: None,
            sending: None,
            forward: None,
            routing: None,
            linking: None,
            chat_key_label: String::new(),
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
            contributions: Vec::new(),
            going: false,
        }
    }

    // MARK: Reading

    pub(crate) fn poll(&mut self) -> Option<Outcome> {
        while let Ok(read) = self.results.try_recv() {
            self.read = true;
            self.error = read.error;
            if let Some(listed) = read.contributions {
                self.plugin_navs = navs(&listed);
                self.contributions = list(&listed["contributions"]).to_vec();
                self.settings = settings(&listed);
                self.renav();
                self.chat_items = chat_items(&listed);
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
            if let Some(secrets) = read.secrets {
                self.secrets = secrets;
                self.ask_again();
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
                                let mut view = View::new(page, filter);
                                view.drafts = self.kept_drafts(&shown);
                                view.open_trees = self.kept_trees(&shown);
                                self.view = Some(view);
                            }
                        }
                        self.prune_drafts();
                    }
                    Ok(None) => {
                        self.gone = true;
                        self.view = None;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        }
        // An ask whose node changed would do what the owner was not asked.
        if let Some(asking) = &self.asking {
            let now = self.view.as_ref().and_then(|view| view.node(&asking.node));
            if now != Some(&asking.was) {
                self.asking = None;
                self.status = Some((
                    "That changed while you were asked; look again.".into(),
                    true,
                ));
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
        if let Some(Ok((request, result))) = self.deciding.as_ref().map(mpsc::Receiver::try_recv) {
            self.deciding = None;
            match result {
                Ok(notice) => {
                    self.decided.insert(request, Instant::now());
                    self.status = Some((notice, false));
                }
                Err(error) => self.status = Some((error, true)),
            }
            self.ask_again();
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
        if let Some(forward) = &mut self.forward {
            forward.poll();
        }
        if let Some(outcome) = self.poll_marks() {
            return Some(outcome);
        }
        match self.routing.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(Ok(entry))) => {
                self.routing = None;
                return Some(Outcome::Open(entry));
            }
            Some(Ok(Err(error))) => {
                self.routing = None;
                self.status = Some((error, true));
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.routing = None,
            _ => {}
        }
        match self.linking.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(said)) => {
                self.linking = None;
                self.status = Some(said);
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.linking = None,
            _ => {}
        }
        self.load_wanted();
        let mut follow = None;
        let mut failures = Vec::new();
        let mut settled = Vec::new();
        self.calls
            .retain(|(plugin, switch, receiver)| match receiver.try_recv() {
                Ok(Ok(reply)) => {
                    follow = Some((plugin.clone(), reply));
                    settled.extend(switch.clone());
                    false
                }
                Ok(Err(error)) => {
                    failures.push(error);
                    settled.extend(switch.clone());
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    settled.extend(switch.clone());
                    false
                }
            });
        if !settled.is_empty()
            && let Some(view) = &mut self.view
        {
            for key in settled {
                view.busy.remove(&key);
            }
            view.changed();
        }
        if let Some(error) = failures.pop() {
            self.status = Some((error, true));
        }
        if let Some((plugin, reply)) = follow {
            if let Some(notice) = reply["notice"].as_str() {
                self.status = Some((notice.to_owned(), false));
            }
            if let Some(on) = plugin_page::on(&reply["on"])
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
        self.back.clear();
        let home = self
            .navs
            .iter()
            .find(|nav| nav.home && nav.on["page"].is_string())
            .or_else(|| {
                self.navs
                    .iter()
                    .find(|nav| nav.on["page"].is_string() && nav.plugin != SETTINGS)
            })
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
        if shown.plugin == SETTINGS {
            *self.wanted.lock().unwrap() = None;
            self.view = Some(View::new(self.local_page(&shown.page), Filter::default()));
            return;
        }
        *self.wanted.lock().unwrap() = Some(shown);
        let _ = self.refresh.try_send(());
    }

    /// The tabs: the plugins' pages, then Settings, then the notice of open
    /// secret requests; a page of the chooser's own shown is built again.
    fn renav(&mut self) {
        self.navs = self.plugin_navs.clone();
        if !self.settings.is_empty() {
            self.navs.push(settings_nav(&self.settings));
        }
        let asking = self.requests_open();
        if asking > 0 {
            self.navs.push(requests_nav(asking));
        }
        if let Some(shown) = self.shown.clone().filter(|shown| shown.plugin == SETTINGS) {
            let page = self.local_page(&shown.page);
            if let Some(view) = &mut self.view {
                view.set_page(page);
            }
        }
    }

    /// The open requests not answered here.
    fn requests_open(&self) -> usize {
        self.secrets
            .iter()
            .filter(|request| !self.decided.contains_key(&request.id))
            .count()
    }

    /// A page of the chooser's own: Settings, or the secret requests.
    fn local_page(&self, page: &str) -> Page {
        match page {
            "requests" => {
                let open: Vec<SecretRequest> = self
                    .secrets
                    .iter()
                    .filter(|request| !self.decided.contains_key(&request.id))
                    .cloned()
                    .collect();
                requests_page(&open)
            }
            _ => settings_page(&self.settings, self.requests_open()),
        }
    }

    /// Whether the chooser's list of secret requests shows.
    fn shows_requests(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.plugin == SETTINGS && shown.page == "requests")
    }

    /// The plugin whose page is shown.
    #[cfg(test)]
    pub(crate) fn shown_plugin(&self) -> Option<&str> {
        self.shown.as_ref().map(|shown| shown.plugin.as_str())
    }

    /// Whether a page of the chooser's own shows.
    #[cfg(test)]
    fn shows_settings(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.plugin == SETTINGS)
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

    fn trees_key(shown: &Shown) -> String {
        format!("page_trees:{}/{}", shown.plugin, shown.page)
    }

    /// The trees this viewer left open on a page, by node key.
    fn kept_trees(&self, shown: &Shown) -> HashSet<String> {
        if !self.remembers {
            return HashSet::new();
        }
        serde_json::from_value(crate::ui::remembered_value(&Self::trees_key(shown)))
            .unwrap_or_default()
    }

    /// Opens or closes the focused card's team, remembered for the page.
    fn toggle_tree(&mut self, icons: &IconSet) {
        let mut toggled = false;
        self.with_view(icons, |view, look| toggled = view.toggle_tree(look));
        if !toggled {
            self.status = Some(("This card has no team to show.".into(), true));
            return;
        }
        if let (Some(view), Some(shown), true) = (&self.view, &self.shown, self.remembers) {
            let mut open: Vec<&String> = view.open_trees.iter().collect();
            open.sort();
            crate::ui::remember_value(
                &Self::trees_key(shown),
                serde_json::to_value(open).unwrap_or_default(),
            );
        }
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
            asks: &self.asks,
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

    /// Whether `key` is a node naming a chat by its `chat_key`, such as an app in use.
    fn names_chat(&self, key: &str) -> bool {
        self.view
            .as_ref()
            .and_then(|view| view.node(key))
            .and_then(|node| node["chat_key"].as_str())
            .is_some_and(|key| !key.is_empty())
    }

    /// Whether `key` is a node with its own `actions`, such as a list's row.
    fn has_actions(&self, key: &str) -> bool {
        self.view
            .as_ref()
            .and_then(|view| view.node(key))
            .is_some_and(|node| node["actions"].as_array().is_some_and(|a| !a.is_empty()))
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
            conversation_key: text(&agent["conversation_key"]).to_owned(),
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
        let receiver = crate::background(move || read_answers(&worker, &agent));
        self.reading = Some((key, receiver));
    }

    /// Answers the focused card with its `n`th answer, once: its agent's
    /// open secrets request first, else its question or approval.
    fn answer(&mut self, n: usize) {
        let Some(agent) = self.chosen() else {
            return;
        };
        if self.held(&agent.conversation_key) {
            self.status = Some((
                format!("{}'s card just changed; read it, then answer.", agent.title),
                true,
            ));
            return;
        }
        if let Some(ask) = self.asks.get(&agent.conversation_key) {
            let request = ask.request.clone();
            return self.decide(&request, n);
        }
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
        let key = agent.key.clone();
        let receiver = crate::background(move || (key, send_answer(&worker, &agent, &answers, n)));
        self.answering = Some(receiver);
    }

    // MARK: Secrets

    /// The cards' requests again, from what the worker lists and what was
    /// answered here; a request answered here stays hidden while the worker
    /// still lists it, this long at most.
    fn ask_again(&mut self) {
        let listed: HashSet<&str> = self.secrets.iter().map(|r| r.id.as_str()).collect();
        self.decided
            .retain(|id, at| listed.contains(id.as_str()) && at.elapsed() < RESTORE);
        self.vaults.retain(|id, _| listed.contains(id.as_str()));
        if self
            .vault_menu
            .as_ref()
            .is_some_and(|(id, _)| !listed.contains(id.as_str()))
        {
            self.vault_menu = None;
        }
        if self
            .typing_answer
            .as_ref()
            .is_some_and(|(id, _)| !listed.contains(id.as_str()))
        {
            self.typing_answer = None;
        }
        if self
            .always
            .as_ref()
            .is_some_and(|id| !listed.contains(id.as_str()))
        {
            self.always = None;
        }
        let decided: HashSet<String> = self.decided.keys().cloned().collect();
        self.asks = crate::secrets_ui::asks(&self.secrets, &self.vaults, &decided);
        // A card whose request came, went, or gave way to another holds its
        // keys a moment.
        let now = Instant::now();
        for (key, ask) in &self.asks {
            let shown = self.changed.get(key).and_then(|(id, _)| id.as_deref());
            if shown != Some(ask.request.as_str()) {
                self.changed
                    .insert(key.clone(), (Some(ask.request.clone()), now));
            }
        }
        for (key, (id, at)) in &mut self.changed {
            if id.is_some() && !self.asks.contains_key(key) {
                (*id, *at) = (None, now);
            }
        }
        self.changed
            .retain(|_, (id, at)| id.is_some() || at.elapsed() < HOLD);
        self.renav();
    }

    /// Whether the card of `conversation` changed too lately to answer.
    fn held(&self, conversation: &str) -> bool {
        self.changed
            .get(conversation)
            .is_some_and(|(_, at)| at.elapsed() < HOLD)
    }

    /// Answers a secrets request with its `n`th choice; the vault choice
    /// opens the save's vaults instead.
    fn decide(&mut self, id: &str, n: usize) {
        let Some(request) = self.secrets.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        let choices = crate::secrets_ui::choices(&request);
        let Some(&choice) = choices.get(n) else {
            return;
        };
        if self.deciding.is_some() {
            return;
        }
        if choice == crate::secrets_ui::Choice::Vault {
            let Some(save) = &request.save else {
                return;
            };
            let current = self.vaults.get(id).unwrap_or(&save.vault.id).clone();
            let items = save
                .vaults
                .iter()
                // Past nine, the arrows and Enter pick; no key is typed.
                .zip(('1'..='9').chain(std::iter::repeat('\u{2007}')))
                .map(|(vault, key)| {
                    dialog::Item::new(key, vault.name.clone(), vault.id.clone())
                        .checked(vault.id == current)
                })
                .collect();
            let mut menu = dialog::Menu::new(format!("Save {} to", save.title), items);
            menu.selected = save
                .vaults
                .iter()
                .position(|vault| vault.id == current)
                .unwrap_or_default();
            self.vault_menu = Some((id.to_owned(), menu));
            return;
        }
        if choice == crate::secrets_ui::Choice::Allow(Scope::Always) {
            self.always = Some(id.to_owned());
            return;
        }
        if choice == crate::secrets_ui::Choice::Answer {
            self.typing_answer = Some((id.to_owned(), zeroize::Zeroizing::new(String::new())));
            return;
        }
        self.send_decision(request, choice);
    }

    /// A key in an ask's masked field: typing, Backspace, Ctrl+U, Enter to
    /// send what was typed, Esc to leave it unanswered.
    fn answer_key(&mut self, key: KeyEvent) {
        let Some((id, typed)) = &mut self.typing_answer else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.typing_answer = None,
            KeyCode::Enter if !typed.is_empty() => {
                let id = id.clone();
                let value =
                    vendetta_protocol::secrets::SecretValue::new(std::mem::take(&mut **typed));
                self.typing_answer = None;
                let Some(request) = self.secrets.iter().find(|r| r.id == id).cloned() else {
                    return;
                };
                if self.deciding.is_some() {
                    self.status =
                        Some(("Another answer is on its way; type it again.".into(), true));
                    return;
                }
                let worker = self.worker.clone();
                let receiver = crate::background(move || {
                    let call = |method: &str, params: Value| worker.call(method, params);
                    let result = crate::secrets_ui::decide_with(
                        &call,
                        &request,
                        crate::secrets_ui::Choice::Answer,
                        None,
                        Some(value),
                    );
                    (id, result)
                });
                self.deciding = Some(receiver);
            }
            KeyCode::Backspace => {
                typed.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => typed.clear(),
            KeyCode::Char(ch)
                if crate::keys::plain(&key)
                    && typed.len() + ch.len_utf8() <= vendetta_protocol::secrets::MAX_VALUE =>
            {
                typed.push(ch);
            }
            _ => {}
        }
    }

    /// Sends the owner's answer to `request`, a save's to the vault picked
    /// here.
    fn send_decision(&mut self, request: SecretRequest, choice: crate::secrets_ui::Choice) {
        let id = request.id.clone();
        let picked = self.vaults.get(&id).cloned();
        let worker = self.worker.clone();
        let receiver = crate::background(move || {
            let call = |method: &str, params: Value| worker.call(method, params);
            let result = crate::secrets_ui::decide(&call, &request, choice, picked.as_ref());
            (id, result)
        });
        self.deciding = Some(receiver);
    }

    fn vault_key(&mut self, key: KeyEvent, keys: &Keys) {
        let Some((id, menu)) = &mut self.vault_menu else {
            return;
        };
        match menu.key(key, keys) {
            dialog::Pick::Chosen(vault) => {
                self.vaults.insert(id.clone(), vault);
                self.vault_menu = None;
                self.ask_again();
            }
            dialog::Pick::Closed => self.vault_menu = None,
            dialog::Pick::None => {}
        }
    }

    // MARK: Keys

    /// The text of the multiline field Enter asked to edit, once.
    pub(crate) fn take_edit(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.edit_wanted) {
            return None;
        }
        let asking = self.asking.as_ref()?;
        let field = asking.ask.fields.get(asking.typing?)?;
        field.multiline.then(|| field.value.clone())
    }

    /// What came back from the owner's editor for the field being typed
    /// into: its new text, line ends made `\n`; one over the field's bound,
    /// or an editor that failed, leaves it as it was and says so.
    pub(crate) fn edited(&mut self, edited: anyhow::Result<Option<String>>) {
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        let Some(field) = asking.typing.and_then(|at| asking.ask.fields.get_mut(at)) else {
            return;
        };
        match edited {
            Ok(Some(text)) => {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if vendetta_kit::ui::field_text(&text, true) {
                    field.value = text;
                } else {
                    self.status = Some((
                        format!(
                            "{} takes at most {} characters, one per line or tab; it is as it was.",
                            field.label,
                            vendetta_kit::ui::MULTILINE_MAX
                        ),
                        true,
                    ));
                }
            }
            Ok(None) => {
                self.status = Some((
                    "The editor quit with an error; the field is as it was.".into(),
                    true,
                ));
            }
            Err(error) => self.status = Some((format!("{error:#}"), true)),
        }
    }

    pub(crate) fn paste(&mut self, pasted: &str) {
        if let Some((_, typed)) = &mut self.typing_answer {
            // A pasted code: its first line, as typed.
            let line = pasted.lines().next().unwrap_or_default();
            if typed.len() + line.len() <= vendetta_protocol::secrets::MAX_VALUE {
                typed.push_str(line);
            }
            return;
        }
        if let Some(prompt) = self.prompt.as_mut().filter(|p| p.sending.is_none()) {
            prompt.text.push_str(&dialog::pasted_line(pasted));
        } else if let Some(forward) = &mut self.forward {
            forward.query.push_str(&dialog::pasted_line(pasted));
            forward.selected = 0;
        } else if let Some(view) = self.view.as_mut().filter(|view| view.searching) {
            let mut filter = view.filter.clone();
            filter.query.push_str(&dialog::pasted_line(pasted));
            self.set_filter(filter);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys, icons: &IconSet) -> Outcome {
        self.status = None;
        self.chat_key_label = keys.label(Action::OpenChat);
        // A key before the frame that shows the selection acts on it too.
        self.settle();
        let action = keys.page_action(key);
        if self.help {
            if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                self.help = false;
            }
            return Outcome::Stay;
        }
        if self.vault_menu.is_some() {
            self.vault_key(key, keys);
            return Outcome::Stay;
        }
        if self.typing_answer.is_some() {
            self.answer_key(key);
            return Outcome::Stay;
        }
        if self.asking.is_some() {
            self.ask_key(key, action);
            return Outcome::Stay;
        }
        if let Some(id) = self.always.clone() {
            match action {
                Some(Action::Confirm) => {
                    self.always = None;
                    let request = self.secrets.iter().find(|r| r.id == id).cloned();
                    if let Some(request) = request
                        && self.deciding.is_none()
                    {
                        self.send_decision(
                            request,
                            crate::secrets_ui::Choice::Allow(Scope::Always),
                        );
                    }
                }
                Some(Action::Cancel | Action::Quit) => self.always = None,
                _ => {}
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
        if let Some(forward) = &mut self.forward {
            match forward.key(key, action) {
                forward::Picked::Stay => {}
                forward::Picked::Cancel => self.forward = None,
                forward::Picked::Agent(agent) => {
                    let draft = self.forward.take().map(|forward| forward.draft);
                    self.prompt = Some(Prompt {
                        process_key: agent.process_key,
                        pid: agent.pid,
                        title: agent.title,
                        text: draft.unwrap_or_default(),
                        sending: None,
                    });
                }
            }
            return Outcome::Stay;
        }
        if self.composer.is_some() {
            self.composer_key(key, action);
            return Outcome::Stay;
        }
        if self.sending.is_some() {
            self.sending_key(key, action);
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
        // After `g`, a plugin page's letter, as in Chats, opens it.
        if std::mem::take(&mut self.going) {
            if let KeyCode::Char(c) = key.code
                && crate::keys::plain(&key)
            {
                match self.nav_letters().into_iter().find(|n| n.letter == c) {
                    Some(nav) => self.open_page(&nav.plugin, &nav.page),
                    None => self.status = Some((format!("No plugin page has {c}."), true)),
                }
            }
            return Outcome::Stay;
        }
        // A card's answers, by their number.
        if let KeyCode::Char(digit @ '1'..='9') = key.code
            && crate::keys::plain(&key)
            && action.is_none()
        {
            self.answer(usize::from(digit as u8 - b'1'));
            return Outcome::Stay;
        }
        match action {
            Some(Action::Cancel) => {
                if let Some(view) = &mut self.view
                    && view.marking.take().is_some()
                {
                    view.changed();
                    return Outcome::Stay;
                }
                if let Some(view) = &self.view
                    && !view.filter.query.is_empty()
                {
                    let mut filter = view.filter.clone();
                    filter.query.clear();
                    self.set_filter(filter);
                    return Outcome::Stay;
                }
                if self.go_back() {
                    return Outcome::Stay;
                }
                return Outcome::Close;
            }
            Some(Action::GoToPage) => {
                self.going = true;
                self.status = Some(("A plugin page's letter…".into(), false));
            }
            Some(Action::Mark) => self.mark(),
            Some(Action::SendMarks) => self.open_sending(),
            Some(Action::NextFile | Action::PreviousFile) => {
                if let Some(view) = &mut self.view {
                    view.next_file(action == Some(Action::NextFile));
                }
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
            Some(Action::Switch) => match self.view.as_ref().and_then(View::switched) {
                Some(filter) => self.set_filter(filter),
                None => self.status = Some(("This page has no switch.".into(), true)),
            },
            Some(Action::ToggleBranch) => self.toggle_tree(icons),
            Some(Action::OpenChat) => match self.focus() {
                Some(focus) => self.node_chat(&focus),
                None => self.status = Some(("Select a row that names a chat.".into(), true)),
            },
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
                let down = action == Some(Action::PageDown);
                self.with_view(icons, |view, look| view.page(down, look));
            }
            Some(Action::Confirm) => return self.activate(),
            Some(action) if MENU.iter().any(|(item, _)| *item == action) => {
                return self.act(action);
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// The plugins' pages by letter, the same as in Chats.
    pub(crate) fn nav_letters(&self) -> Vec<crate::chat::nav::NavLetter> {
        crate::chat::nav::letters(&self.contributions)
    }

    fn search_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(view) = &mut self.view else {
            return;
        };
        let mut filter = view.filter.clone();
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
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
            Some(Action::Down) => filtering.selected = crate::select::next(at, rows.len()),
            Some(Action::Up) => filtering.selected = crate::select::previous(at, rows.len()),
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
            crate::select::next(at, count)
        } else {
            crate::select::previous(at, count)
        };
        let nav = self.navs[next].clone();
        self.run_nav(&nav)
    }

    fn run_nav(&mut self, nav: &Nav) -> Outcome {
        self.back.clear();
        match plugin_page::on(&nav.on) {
            Some(On::Page(page)) => {
                self.show(&nav.plugin, &page);
                Outcome::Stay
            }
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
            Act::Swap(page) => {
                self.show(&plugin, &page);
                Outcome::Stay
            }
            Act::Confirm(question, on, node) => {
                self.confirm = Some((question, on, node));
                Outcome::Stay
            }
            Act::Mark => {
                self.mark();
                Outcome::Stay
            }
            Act::Ask(node, item, ask) => {
                let was = self
                    .view
                    .as_ref()
                    .and_then(|view| view.node(&node))
                    .cloned()
                    .unwrap_or_default();
                let selected = match ask.choices.first() {
                    Some(choice) if !choice.destructive => Some(0),
                    _ => None,
                };
                let typing = (!ask.fields.is_empty()).then_some(0);
                self.asking = Some(Asking {
                    page: self.shown.as_ref().map(|shown| shown.page.clone()),
                    plugin,
                    node,
                    item,
                    ask,
                    selected,
                    typing,
                    was,
                });
                Outcome::Stay
            }
            Act::Say(words) => {
                self.status = Some((words, true));
                Outcome::Stay
            }
            Act::Menu => {
                self.open_menu(None);
                Outcome::Stay
            }
        }
    }

    /// Keys on an open `ask`: the arrows and Enter, or a choice's number;
    /// Esc cancels.
    fn ask_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(asking) = &mut self.asking else {
            return;
        };
        let count = asking.ask.choices.len();
        let fields = asking.ask.fields.len();
        // In a field, keys type (Space flips a switch); the arrows, Tab, and
        // Enter move between the fields and on to the choices.
        if let Some(at) = asking.typing {
            let plain = crate::keys::plain(&key);
            let toggle = asking.ask.fields[at].toggle;
            let multiline = asking.ask.fields[at].multiline;
            match key.code {
                KeyCode::Esc => self.asking = None,
                // A multiline field is written in the owner's editor.
                KeyCode::Enter if multiline => self.edit_wanted = true,
                KeyCode::Char('u')
                    if multiline && key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    asking.ask.fields[at].value.clear();
                }
                _ if multiline
                    && !matches!(
                        key.code,
                        KeyCode::Tab | KeyCode::Down | KeyCode::BackTab | KeyCode::Up
                    ) => {}
                KeyCode::Enter | KeyCode::Tab | KeyCode::Down => {
                    asking.typing = (at + 1 < fields).then_some(at + 1);
                    if asking.typing.is_none() && asking.selected.is_none() && count > 0 {
                        asking.selected = Some(0);
                    }
                }
                KeyCode::BackTab | KeyCode::Up => asking.typing = Some(at.saturating_sub(1)),
                KeyCode::Char(' ') if toggle && plain => asking.ask.fields[at].flip(),
                _ if toggle => {}
                KeyCode::Backspace => {
                    asking.ask.fields[at].value.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    asking.ask.fields[at].value.clear();
                }
                KeyCode::Char(ch) if plain => {
                    let value = &mut asking.ask.fields[at].value;
                    if value.chars().count() < 400 {
                        value.push(ch);
                    }
                }
                _ => {}
            }
            return;
        }
        // From the first choice, Up goes back to the last field.
        if fields > 0
            && matches!(action, Some(Action::Up | Action::PreviousProject))
            && asking.selected.is_none_or(|at| at == 0)
        {
            asking.typing = Some(fields - 1);
            return;
        }
        let picked = match (key.code, action) {
            (KeyCode::Char(digit @ '1'..='9'), _) if crate::keys::plain(&key) => {
                Some(usize::from(digit as u8 - b'1'))
            }
            (_, Some(Action::Confirm)) => asking.selected,
            (_, Some(Action::Down | Action::NextProject)) if count > 0 => {
                asking.selected = Some(
                    asking
                        .selected
                        .map_or(0, |at| crate::select::next(at, count)),
                );
                None
            }
            (_, Some(Action::Up | Action::PreviousProject)) if count > 0 => {
                asking.selected = Some(
                    asking
                        .selected
                        .map_or(count - 1, |at| (at + count - 1) % count),
                );
                None
            }
            (_, Some(Action::Cancel | Action::Quit)) => {
                self.asking = None;
                None
            }
            _ => None,
        };
        let Some(index) = picked else {
            return;
        };
        let Some(asking) = self.asking.take() else {
            return;
        };
        let Some(choice) = asking.ask.choices.get(index) else {
            self.asking = Some(asking);
            return;
        };
        if let Some(sent) = choice.call {
            let params = plugin_page::call_params(
                &asking.plugin,
                asking.page.as_deref(),
                &asking.node,
                asking.item,
                sent,
                asking.ask.context(),
            );
            self.call(&asking.plugin, params);
        }
    }

    /// Follows a node's `on`: a page, an app page, a plugin action, or a
    /// filter.
    fn follow(&mut self, plugin: &str, on: On, node: &str, item: Option<usize>) -> Outcome {
        match on {
            On::Page(page) if plugin == SETTINGS && page == "requests" => {
                self.open_page(SETTINGS, "requests");
                Outcome::Stay
            }
            On::Page(page) if plugin == SETTINGS => {
                let entry = node
                    .strip_prefix("settings:")
                    .and_then(|at| at.parse::<usize>().ok())
                    .and_then(|at| self.settings.get(at))
                    .cloned();
                if let Some(entry) = entry {
                    self.open_page(&entry.plugin, &page);
                }
                Outcome::Stay
            }
            On::Page(page) => {
                self.open_page(plugin, &page);
                Outcome::Stay
            }
            On::Url(url) => {
                self.status = Some((format!("Open it in a browser: {url}"), false));
                Outcome::Stay
            }
            On::Copy(copied) => {
                self.worker.copy(&copied);
                self.status = Some((
                    format!("Copied {}", dialog::head(&dialog::one_line(&copied), 80)),
                    false,
                ));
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
                Route::NewAgent { project, draft } => Outcome::NewAgent { project, draft },
                Route::Forward(draft) => {
                    self.forward = Some(forward::Forward::open(&self.worker, draft));
                    Outcome::Stay
                }
                Route::Schedules => Outcome::Schedules,
                Route::Schedule(id) => Outcome::Open(Entry::Schedule(id)),
                Route::Tasks => Outcome::Tasks,
                Route::Task(id) => Outcome::Open(Entry::Task(id)),
                Route::Project { name, .. } => Outcome::Project(name),
                Route::Home => {
                    self.open_home();
                    Outcome::Stay
                }
                Route::Chat(topic) | Route::Terminal(topic) => {
                    self.find_chat(topic);
                    Outcome::Stay
                }
                Route::NodeChat => {
                    self.node_chat(node);
                    Outcome::Stay
                }
                Route::PageView { page, preview } => {
                    self.open_page_view(node, page, preview);
                    Outcome::Stay
                }
                Route::Settings if !self.settings.is_empty() => {
                    self.open_page(SETTINGS, "settings");
                    Outcome::Stay
                }
                Route::PluginPage { plugin, page } => {
                    self.open_page(&plugin, &page);
                    Outcome::Stay
                }
                Route::Settings => {
                    self.status = Some((
                        "No plugin offers settings here; the rest is config.toml.".into(),
                        false,
                    ));
                    Outcome::Stay
                }
            },
        }
    }

    /// Calls a node's action; a switch flipped shows busy until it answers.
    fn call(&mut self, plugin: &str, params: Value) {
        let switch = self.view.as_mut().and_then(|view| {
            let key = params["node"].as_str()?.to_owned();
            let node = view.node(&key)?;
            (node["kind"] == "toggle_row" && params["item"].is_null()).then_some(())?;
            view.busy.insert(key.clone());
            view.changed();
            Some(key)
        });
        let worker = self.worker.clone();
        let receiver = crate::background(move || worker.call("ui_call", params));
        self.calls.push((plugin.to_owned(), switch, receiver));
    }

    /// A page opened from the one shown, which Esc comes back to as it was
    /// left.
    fn open_page(&mut self, plugin: &str, page: &str) {
        if let Some(shown) = self.shown.clone()
            && (shown.plugin != plugin || shown.page != page)
            && !self.gone
        {
            self.back.push((shown, self.view.take()));
            if self.back.len() > BACK {
                self.back.remove(0);
            }
        }
        self.show(plugin, page);
    }

    /// A plugin's page, as a plugin action or its letter opens it.
    pub(crate) fn open_plugin_page(&mut self, plugin: &str, page: &str) {
        self.open_page(plugin, page);
    }

    /// The Settings tab, as the kit's `settings` key opens it: its rows fill
    /// in once the plugins are read.
    pub(crate) fn open_settings(&mut self) {
        self.open_page(SETTINGS, "settings");
    }

    /// Back to the page this one was opened from; whether there was one.
    fn go_back(&mut self) -> bool {
        let Some((shown, view)) = self.back.pop() else {
            return false;
        };
        self.shown = Some(shown.clone());
        self.view = view;
        self.gone = false;
        self.answers = None;
        self.answered.clear();
        self.composer = None;
        if shown.plugin == SETTINGS {
            *self.wanted.lock().unwrap() = None;
            let page = self.local_page(&shown.page);
            if let Some(view) = &mut self.view {
                view.set_page(page);
            }
            return true;
        }
        *self.wanted.lock().unwrap() = Some(shown);
        let _ = self.refresh.try_send(());
        true
    }

    /// The agent of the apps' chat `topic`, as the plugins that bind chats
    /// say, to open it here.
    /// The chat a node names by its `chat_key`: its agent's pane.
    fn node_chat(&mut self, node: &str) {
        let key = self
            .view
            .as_ref()
            .and_then(|view| view.node(node))
            .and_then(|node| node["chat_key"].as_str())
            .filter(|key| !key.is_empty())
            .map(str::to_owned);
        let Some(key) = key else {
            self.status = Some(("This names no chat.".into(), true));
            return;
        };
        let worker = self.worker.clone();
        self.status = Some(("Finding that chat's agent…".into(), false));
        let receiver = crate::background(move || links::conversation_agent(&worker, &key));
        self.routing = Some(receiver);
    }

    /// A pages-folder page: a terminal cannot draw it, so its web link opens in
    /// the browser, the line saying so, and the key to its chat when the node names one.
    fn open_page_view(&mut self, node: &str, page: String, preview: bool) {
        let (title, chat) = self
            .view
            .as_ref()
            .and_then(|view| view.node(node))
            .map(|node| {
                (
                    node["title"].as_str().unwrap_or_default().to_owned(),
                    node["chat_key"].as_str().is_some_and(|key| !key.is_empty()),
                )
            })
            .unwrap_or_default();
        let title = match (title.is_empty(), preview) {
            (_, true) => "the preview".to_owned(),
            (true, false) => page.clone(),
            (false, false) => title,
        };
        let chat = chat.then(|| self.chat_key_label.clone());
        let worker = self.worker.clone();
        self.status = Some((format!("Opening {title}…"), false));
        let receiver = crate::background(move || match links::page_link(&worker, &page) {
            Ok((link, web)) => {
                let opened = worker.open(&link);
                (
                    links::said(&title, &link, web, opened, chat.as_deref()),
                    false,
                )
            }
            Err(error) => (error, true),
        });
        self.linking = Some(receiver);
    }

    fn find_chat(&mut self, topic: String) {
        let worker = self.worker.clone();
        self.status = Some(("Finding that chat's agent…".into(), false));
        let receiver = crate::background(move || chat_agent(&worker, &topic));
        self.routing = Some(receiver);
    }

    /// The lazy files in view that want their lines: each asked for once.
    fn load_wanted(&mut self) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let wanted: Vec<String> = match &self.view {
            Some(view) => view.wanted.borrow_mut().drain(..).collect(),
            None => return,
        };
        for key in wanted {
            if self
                .view
                .as_mut()
                .and_then(|view| view.load(&key))
                .is_some()
            {
                self.call(
                    &shown.plugin,
                    json!({"plugin": shown.plugin, "page": shown.page, "node": key, "item": 0}),
                );
            }
        }
    }

    // MARK: Marks

    fn marks_key(shown: &Shown) -> String {
        format!("page_marks:{}/{}", shown.plugin, shown.page)
    }

    /// This viewer's mark drafts on a page, as they were left.
    fn kept_drafts(&self, shown: &Shown) -> Vec<Draft> {
        if !self.remembers {
            return Vec::new();
        }
        serde_json::from_value(crate::ui::remembered_value(&Self::marks_key(shown)))
            .unwrap_or_default()
    }

    fn save_drafts(&mut self) {
        let (Some(view), Some(shown)) = (&mut self.view, &self.shown) else {
            return;
        };
        view.changed();
        if self.remembers {
            crate::ui::remember_value(
                &Self::marks_key(shown),
                if view.drafts.is_empty() {
                    Value::Null
                } else {
                    serde_json::to_value(&view.drafts).unwrap_or_default()
                },
            );
        }
    }

    /// Drafts whose place left the page go, with a word.
    fn prune_drafts(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        let before = view.drafts.len();
        let nodes = &view.page.nodes;
        view.drafts.retain(|draft| {
            nodes.get(&draft.node).is_some_and(|node| {
                diffs::mark_of(node).is_some()
                    && draft.line.is_none_or(|line| {
                        node["lines"]
                            .as_array()
                            .is_some_and(|lines| draft.end_line.unwrap_or(line) < lines.len())
                    })
            })
        });
        let gone = before - view.drafts.len();
        if gone > 0 {
            self.status = Some((
                if gone == 1 {
                    "A mark's place left the page.".into()
                } else {
                    "Some marks' places left the page.".into()
                },
                true,
            ));
            self.save_drafts();
        }
    }

    /// Where a mark is, in words: its file and its lines, or the whole file.
    fn place(view: &View, node: &str, line: Option<usize>, end_line: Option<usize>) -> String {
        let Some(found) = view.node(node) else {
            return node.to_owned();
        };
        let mark = diffs::mark_of(found);
        let file = if found["kind"] == "diff_file" {
            Some(found)
        } else {
            view.page.nodes.values().find(|other| {
                other["kind"] == "diff_file"
                    && other["children"]
                        .as_array()
                        .is_some_and(|children| children.iter().any(|child| child == node))
            })
        };
        let named = file
            .and_then(|file| file["path"].as_str())
            .map(str::to_owned)
            .or_else(|| mark.as_ref().map(|mark| mark.item.clone()))
            .unwrap_or_else(|| node.to_owned());
        let at = mark
            .and_then(|mark| diffs::mark_where(&mark, line, end_line))
            .unwrap_or_else(|| "whole file".into());
        format!("{named} · {at}")
    }

    /// `m` or Enter on a line or a file: a line starts a pick and a second
    /// press writes its note; a line or file with a draft edits it.
    fn mark(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        if !takes_marks(&view.page) {
            self.status = Some(("This page takes no marks.".into(), true));
            return;
        }
        let Some((key, item)) = view.spot() else {
            return;
        };
        let Some(node) = view.node(&key).cloned() else {
            return;
        };
        if diffs::mark_of(&node).is_none() {
            self.status = Some(("Select a diff line or a file to mark it.".into(), true));
            return;
        }
        let (line, end_line) = match (text(&node["kind"]), item) {
            ("diff_file", None) => (None, None),
            ("diff_hunk", Some(line)) => match view.marking.take() {
                Some((node, anchor)) if node == key => {
                    let (line, end) = diffs::mark_range(anchor, line);
                    (Some(line), end)
                }
                _ => {
                    if let Some(index) = view
                        .drafts
                        .iter()
                        .position(|draft| draft.node == key && draft.line == Some(line))
                    {
                        return self.edit_draft(index);
                    }
                    view.marking = Some((key, line));
                    self.status = Some((
                        "Move to take more lines, then m or Enter to write the note; Esc cancels."
                            .into(),
                        false,
                    ));
                    return;
                }
            },
            _ => {
                self.status = Some(("Select a diff line or a file to mark it.".into(), true));
                return;
            }
        };
        if line.is_none()
            && let Some(index) = view
                .drafts
                .iter()
                .position(|draft| draft.node == key && draft.line.is_none())
        {
            return self.edit_draft(index);
        }
        let place = Self::place(view, &key, line, end_line);
        self.composer = Some(Composer {
            node: key,
            line,
            end_line,
            draft: None,
            place,
            text: String::new(),
        });
    }

    fn edit_draft(&mut self, index: usize) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(draft) = view.drafts.get(index) else {
            return;
        };
        self.composer = Some(Composer {
            node: draft.node.clone(),
            line: draft.line,
            end_line: draft.end_line,
            draft: Some(index),
            place: Self::place(view, &draft.node, draft.line, draft.end_line),
            text: draft.note.clone(),
        });
    }

    /// Typing the note; Enter keeps it (an edited one emptied goes), Esc
    /// drops what was typed.
    fn composer_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(composer) = &mut self.composer else {
            return;
        };
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            if composer.text.chars().count() < page_marks::MAX_NOTE {
                composer.text.push(character);
            }
            return;
        }
        match action {
            Some(Action::Cancel) => self.composer = None,
            Some(Action::Backspace) => {
                composer.text.pop();
            }
            Some(Action::ClearInput) => composer.text.clear(),
            Some(Action::Confirm) => self.keep_note(),
            _ => {}
        }
    }

    fn keep_note(&mut self) {
        let Some(composer) = self.composer.take() else {
            return;
        };
        let Some(view) = &mut self.view else {
            return;
        };
        let note = composer.text.trim().to_owned();
        let words = match composer.draft {
            Some(index) if note.is_empty() => {
                if index < view.drafts.len() {
                    view.drafts.remove(index);
                }
                format!("Mark {} deleted.", index + 1)
            }
            Some(index) => {
                if let Some(draft) = view.drafts.get_mut(index) {
                    draft.note = note;
                }
                format!("Mark {} kept.", index + 1)
            }
            None if note.is_empty() => {
                self.composer = Some(composer);
                self.status = Some(("Write a note for the agent first.".into(), true));
                return;
            }
            None if view.drafts.len() >= page_marks::MAX_MARKS => {
                self.status = Some((
                    format!(
                        "At most {} marks in one send; send these first.",
                        page_marks::MAX_MARKS
                    ),
                    true,
                ));
                return;
            }
            None => {
                view.drafts.push(Draft {
                    node: composer.node,
                    line: composer.line,
                    end_line: composer.end_line,
                    note,
                });
                format!("Mark {} kept.", view.drafts.len())
            }
        };
        self.save_drafts();
        self.status = Some((words, false));
    }

    fn open_sending(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(shown) = self.shown.clone() else {
            return;
        };
        if view.drafts.is_empty() {
            self.status = Some(("Mark a line or a file first.".into(), true));
            return;
        }
        self.sending = Some(Sending {
            shown,
            text: String::new(),
            selected: 0,
            sending: None,
        });
    }

    /// Typing the message, the arrows choosing a mark (Enter on it edits it,
    /// Delete deletes it), Ctrl+s or Enter on the message sends them.
    fn sending_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let count = self.view.as_ref().map_or(0, |view| view.drafts.len());
        let Some(sending) = &mut self.sending else {
            return;
        };
        if sending.sending.is_some() {
            return;
        }
        // The message is row `count`, after the marks.
        let on_message = sending.selected >= count;
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            sending.selected = count;
            sending.text.push(character);
            return;
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.send_marks();
        }
        if key.code == KeyCode::Delete && !on_message {
            let index = sending.selected;
            if let Some(view) = &mut self.view
                && index < view.drafts.len()
            {
                view.drafts.remove(index);
            }
            self.save_drafts();
            if count <= 1 {
                self.sending = None;
            }
            return;
        }
        match action {
            Some(Action::Cancel) => self.sending = None,
            Some(Action::Up) => sending.selected = sending.selected.saturating_sub(1),
            Some(Action::Down) => sending.selected = (sending.selected + 1).min(count),
            Some(Action::Backspace) if on_message => {
                sending.text.pop();
            }
            Some(Action::ClearInput) if on_message => sending.text.clear(),
            Some(Action::Confirm) if on_message => self.send_marks(),
            Some(Action::Confirm) => {
                let index = sending.selected;
                self.sending = None;
                self.edit_draft(index);
            }
            _ => {}
        }
    }

    fn send_marks(&mut self) {
        let worker = self.worker.clone();
        let Some(view) = &self.view else {
            return;
        };
        if let Some(problem) = diffs::drafts_problem(&view.drafts) {
            self.status = Some((format!("{problem}."), true));
            return;
        }
        let drafts = view.drafts.clone();
        let Some(sending) = &mut self.sending else {
            return;
        };
        let (shown, message) = (sending.shown.clone(), sending.text.clone());
        let receiver = crate::background(move || {
            deliver_marks(&worker, &shown.plugin, &shown.page, &drafts, &message)
        });
        sending.sending = Some(receiver);
    }

    /// Marks sent go from this page; refused, they stay to send again.
    fn poll_marks(&mut self) -> Option<Outcome> {
        let result = self
            .sending
            .as_ref()
            .and_then(|sending| sending.sending.as_ref())
            .and_then(|receiver| receiver.try_recv().ok())?;
        match result {
            Ok(notice) => {
                let sent = self.sending.take().map(|sending| sending.shown);
                if let (Some(view), Some(sent)) = (&mut self.view, &sent)
                    && self.shown.as_ref() == Some(sent)
                {
                    view.drafts.clear();
                    view.marking = None;
                }
                if let Some(sent) = &sent
                    && self.remembers
                {
                    crate::ui::remember_value(&Self::marks_key(sent), Value::Null);
                }
                self.save_drafts();
                self.status = Some((notice, false));
            }
            Err((error, keep)) => {
                if keep {
                    if let Some(sending) = &mut self.sending {
                        sending.sending = None;
                    }
                } else {
                    self.sending = None;
                }
                self.status = Some((error, true));
            }
        }
        None
    }

    fn open_menu(&mut self, at: Option<(u16, u16)>) {
        if self.shows_requests() {
            self.status = Some((
                "Answer it here by number; its agent is on the Overview.".into(),
                true,
            ));
            return;
        }
        let Some(key) = self.focus() else {
            self.status = Some(("Select an agent or a row for its actions.".into(), true));
            return;
        };
        let agent = self.chosen();
        let mut items: Vec<(Item, String, bool)> = agent
            .as_ref()
            .map(|agent| menu_items(&agent.state))
            .unwrap_or_default()
            .into_iter()
            .map(|(action, label, enabled)| (Item::Own(action), label.to_owned(), enabled))
            .collect();
        let node = self.view.as_ref().and_then(|view| view.node(&key));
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
        // The plugins' items for an agent's chat, as in the apps' chat menu,
        // before the card's own.
        if let Some(agent) = &agent
            && !agent.conversation_key.is_empty()
        {
            let live = agent.state != "exited";
            let at = items
                .iter()
                .position(|(item, _, _)| matches!(item, Item::Plugin(..)))
                .unwrap_or(items.len());
            let chats: Vec<(Item, String, bool)> = self
                .chat_items
                .iter()
                .enumerate()
                .filter(|(_, chat)| chat.live.is_none_or(|wanted| wanted == live))
                .map(|(index, chat)| (Item::Chat(index), chat.label.clone(), true))
                .collect();
            items.splice(at..at, chats);
        }
        if items.is_empty() {
            self.status = Some(("Select an agent or a row for its actions.".into(), true));
            return;
        }
        let selected = items
            .iter()
            .position(|(item, _, _)| *item == Item::Own(Action::Confirm))
            .unwrap_or_default();
        self.menu = Some(Menu {
            key,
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
                let (Some(plugin), Some(key)) = (plugin, key) else {
                    return Outcome::Stay;
                };
                // An action that asks first asks.
                match self
                    .view
                    .as_ref()
                    .and_then(|view| view.action_act(&key, index))
                {
                    Some(act @ Act::Ask(..)) => self.run(act),
                    _ => self.follow(&plugin, on, &key, Some(index)),
                }
            }
            Item::Chat(index) => {
                let (Some(chat), Some(agent)) =
                    (self.chat_items.get(index).cloned(), self.chosen())
                else {
                    return Outcome::Stay;
                };
                self.call(
                    &chat.plugin,
                    json!({"plugin": chat.plugin, "node": chat.id,
                        "context": {"conversation_key": agent.conversation_key}}),
                );
                Outcome::Stay
            }
        }
    }

    /// What a card's keys do: open, message, interrupt, the project's
    /// colour, and the tree's stop, close, rename, schedule, and mute.
    fn act(&mut self, action: Action) -> Outcome {
        if self.shows_requests() {
            self.status = Some((
                "Answer it here by number; its agent is on the Overview.".into(),
                true,
            ));
            return Outcome::Stay;
        }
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
        self.status = Some((format!("Interrupting {}…", agent.title), false));
        let receiver = crate::background(move || {
            interrupt(&worker, &agent.process_key, agent.pid, &agent.title)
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
            && crate::keys::plain(&key)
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
        let receiver = crate::background(move || deliver(&worker, &process, pid, &title, &text));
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
        let receiver = crate::background(move || {
            worker
                .call("canvas_color", arguments)
                .map(|_| json!({}))
                .map_err(|error| format!("The color was not saved: {error}"))
        });
        self.calls.push((String::new(), None, receiver));
        let _ = self.refresh.try_send(());
    }

    /// A click takes the focus and opens what it lands on; a right-click on
    /// a card opens its actions there; the wheel moves the focus.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent, icons: &IconSet) -> Outcome {
        if self.help
            || self.prompt.is_some()
            || self.picker.is_some()
            || self.confirm.is_some()
            || self.vault_menu.is_some()
            || self.typing_answer.is_some()
            || self.asking.is_some()
            || self.always.is_some()
            || self.composer.is_some()
            || self.sending.is_some()
            || self.forward.is_some()
        {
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
                    if is_card || self.has_actions(&hit) {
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
                let down = mouse.kind == MouseEventKind::ScrollDown;
                self.with_view(icons, |view, look| view.wheel(down, look));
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
            view.settle_top();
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
        let tray = self
            .view
            .as_ref()
            .is_some_and(|view| !view.drafts.is_empty() && takes_marks(&view.page));
        let [tabs, body, marks, footer] = Layout::vertical([
            Constraint::Length(u16::from(self.navs.len() > 1)),
            Constraint::Fill(1),
            Constraint::Length(u16::from(tray)),
            Constraint::Length(1),
        ])
        .areas(area);
        if tray && let Some(view) = &self.view {
            draw_tray(frame, keys, marks.inner(Margin::new(1, 0)), view);
        }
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
        if let Some(composer) = &self.composer {
            draw_composer(frame, keys, body, composer, self.view.as_ref());
        }
        if let (Some(sending), Some(view)) = (&self.sending, &self.view) {
            draw_sending(frame, keys, sending, view);
        }
        if let Some(menu) = &self.menu {
            let title = self
                .chosen()
                .map(|agent| agent.title)
                .or_else(|| {
                    let view = self.view.as_ref()?;
                    let node = view.node(&menu.key)?;
                    Some(
                        [&node["path"], &node["title"], &node["label"]]
                            .into_iter()
                            .map(text)
                            .find(|t| !t.is_empty())
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .unwrap_or_default();
            self.menu_area.set(draw_menu(frame, keys, menu, &title));
        }
        if let Some(picker) = &self.picker {
            draw_picker(frame, keys, picker);
        }
        if let Some(forward) = &self.forward {
            forward.draw(frame, keys);
        }
        if self.filtering.is_some() {
            self.draw_filter(frame, keys);
        }
        if let Some((question, _, _)) = &self.confirm {
            dialog::confirm(frame, keys, question, "", 0);
        }
        if let Some((_, menu)) = &self.vault_menu {
            menu.draw(frame, keys);
        }
        if let Some((id, typed)) = &self.typing_answer
            && let Some(request) = self.secrets.iter().find(|r| r.id == *id)
        {
            draw_answer(frame, keys, request, typed.chars().count());
        }
        if let Some(request) = self
            .always
            .as_ref()
            .and_then(|id| self.secrets.iter().find(|r| r.id == *id))
        {
            let (title, text) = crate::secrets_ui::always_question(request);
            dialog::confirm(frame, keys, &title, &text, 0);
        }
        if let Some(asking) = &self.asking {
            plugin_page::draw_ask(frame, keys, &asking.ask, asking.selected, asking.typing);
        }
        if self.help {
            let pages =
                crate::chat::nav::help_rows(&self.nav_letters(), &keys.label(Action::GoToPage));
            draw_help(frame, keys, &pages);
        }
    }

    fn hints(&self) -> Vec<(Action, &'static str)> {
        if let Some(view) = &self.view
            && view.marking.is_some()
        {
            return vec![
                (Action::Down, "more lines"),
                (Action::Mark, "write the note"),
                (Action::Cancel, "cancel"),
            ];
        }
        let marks = self
            .view
            .as_ref()
            .is_some_and(|view| takes_marks(&view.page));
        // What Enter does on the focused node.
        let focused = self
            .view
            .as_ref()
            .and_then(|view| view.node(view.focus.as_deref()?));
        let enter = match focused {
            Some(node) if node["kind"] == "toggle_row" && !node["on"].is_null() => "switch",
            Some(node) if node["kind"] == "toggle_row" => "act",
            Some(node) if node["kind"] == "button" => "press",
            _ => "open",
        };
        let mut hints = vec![(Action::Confirm, enter), (Action::Search, "search")];
        if marks {
            hints.push((Action::Mark, "mark"));
            if self
                .view
                .as_ref()
                .is_some_and(|view| !view.drafts.is_empty())
            {
                hints.push((Action::SendMarks, "send marks"));
            }
        }
        if self
            .view
            .as_ref()
            .is_some_and(|view| !view.facets().is_empty())
        {
            hints.push((Action::Filter, "filter"));
        }
        if self
            .view
            .as_ref()
            .is_some_and(|view| view.facets().iter().any(|facet| facet.toggle))
        {
            hints.push((Action::Switch, "switch"));
        }
        if let Some(view) = &self.view
            && let Some(focus) = &view.focus
            && let Some(node) = view.page.nodes.get(focus)
            && View::folds(node)
        {
            hints.push((
                Action::ToggleBranch,
                if view.section_open(focus, node) {
                    "close"
                } else {
                    "open"
                },
            ));
        } else if let Some(view) = &self.view
            && let Some(focus) = &view.focus
            && view.tree_shown(focus)
        {
            hints.push((
                Action::ToggleBranch,
                if view.open_trees.contains(focus) {
                    "close team"
                } else {
                    "team"
                },
            ));
        }
        if self.chosen().is_some() {
            hints.extend([(Action::Prompt, "message"), (Action::Actions, "actions")]);
        } else if self.focus().is_some_and(|key| self.has_actions(&key)) {
            hints.push((Action::Actions, "actions"));
        }
        if self.focus().is_some_and(|key| self.names_chat(&key)) {
            hints.push((Action::OpenChat, "chat"));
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
            // A status, a figure in its tone, takes the badge's place.
            let badge = match &nav.status {
                Some(_) => String::new(),
                None => nav
                    .badge
                    .filter(|badge| *badge > 0)
                    .map(|badge| format!(" {badge}"))
                    .unwrap_or_default(),
            };
            let style = if current {
                Style::default().fg(BLUE).bold().underlined()
            } else if nav.plugin == SETTINGS && nav.id == "requests" {
                // A notice: something waits for the owner.
                Style::default().fg(dialog::YELLOW).bold()
            } else {
                Style::default().fg(MUTED)
            };
            match &nav.status {
                Some((figure, tone)) => {
                    spans.push(Span::styled(format!(" {} ", nav.label), style));
                    let color = match tone.as_deref() {
                        Some("ask") => Some(dialog::YELLOW),
                        Some("alarm") => Some(RED),
                        Some("ok") => Some(dialog::GREEN),
                        Some("accent") => Some(BLUE),
                        Some("muted") => Some(MUTED),
                        _ => None,
                    };
                    // `ask` and `alarm` put a dot of their tone before it.
                    if matches!(tone.as_deref(), Some("ask" | "alarm"))
                        && let Some(color) = color
                    {
                        spans.push(Span::styled("● ", Style::default().fg(color)));
                    }
                    spans.push(Span::styled(
                        format!("{figure} "),
                        color.map_or(style, |color| Style::default().fg(color)),
                    ));
                }
                None => spans.push(Span::styled(format!(" {}{badge} ", nav.label), style)),
            }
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

/// An agent's PID, or a sandbox agent's handle, as the tree lists it.
fn agent_pid(agent: &Value) -> u32 {
    if agent["sandbox"].is_object() {
        crate::sandboxes_ui::handle(text(&agent["process_key"]))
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
    send_text(worker, &id, text).map(|_| format!("Sent to {title}."))
}

/// Sends `text` to the live agent `id` once: a refusal says why and keeps
/// it to send again; an unconfirmed send is never sent again.
fn send_text(worker: &Worker, id: &str, text: &str) -> Result<(), (String, bool)> {
    match worker.call("send_message", json!({"id": id, "text": text})) {
        Ok(reply) if reply["submitted"] == true => Ok(()),
        Ok(reply) => {
            let reason = serde_json::from_value::<vendetta_protocol::InputBlockReason>(
                reply["reason"].clone(),
            )
            .unwrap_or(vendetta_protocol::InputBlockReason::Unavailable);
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
    use vendetta_protocol::InputBlockReason;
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
            vendetta_kit::ui::apply(&mut page, &patch);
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
    use vendetta_protocol::{Event, Topic};
    let mut watcher: Option<crate::server::Server> = None;
    let mut held: Option<(Shown, Page)> = None;
    let (mut contributions, mut page, mut colors, mut teams) = (true, true, true, true);
    let mut secrets = true;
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
                    Topic::Secrets,
                    Topic::Resync,
                ],
            ) {
                Ok(connection) => {
                    watcher = Some(connection);
                    (contributions, page, colors, teams, secrets) = (true, true, true, true, true);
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
        let mut shown = wanted.lock().unwrap().clone();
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
            // With no page chosen yet, the contributions choose one: they go
            // at once, and the page comes before the rest.
            if shown.is_none() && read.contributions.is_some() {
                if sender.send(std::mem::take(&mut read)).is_err() {
                    return;
                }
                if let Some(wake) = wake {
                    let _ = wake.try_send(());
                }
                if refresh.recv_timeout(Duration::from_millis(250)).is_ok() {
                    shown = wanted.lock().unwrap().clone();
                    page = true;
                }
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
        if secrets {
            secrets = false;
            // A worker that refuses, or has no secrets, has no requests here:
            // a card never answers one the chooser no longer reads.
            read.secrets = Some(
                call("secret_requests", json!({}))
                    .and_then(|reply| crate::secrets_ui::parse(&reply))
                    .unwrap_or_default(),
            );
        }
        let sent = read.contributions.is_some()
            || read.page.is_some()
            || read.colors.is_some()
            || read.teams.is_some()
            || read.secrets.is_some()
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
                // The clock-driven parts: who manages whom, the colours, and
                // requests that expired.
                (teams, colors, secrets) = (true, true, true);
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
                Ok(Some(Event::Secrets { changed })) => {
                    if changed.contains(&vendetta_protocol::secrets::Changed::Requests) {
                        secrets = true;
                        break;
                    }
                }
                Ok(Some(Event::Resync)) => {
                    (contributions, page, colors, teams, secrets) = (true, true, true, true, true);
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

/// Whether a page takes the owner's marks: its root names the agent's chat,
/// and some node has `mark`.
fn takes_marks(page: &Page) -> bool {
    page.nodes
        .get(&page.root)
        .is_some_and(|root| !text(&root["chat_key"]).is_empty())
        && page
            .nodes
            .values()
            .any(|node| diffs::mark_of(node).is_some())
}

/// The live agent whose chat in the apps is `topic`, as the plugins that
/// bind chats to conversations say.
fn chat_agent(worker: &Worker, topic: &str) -> Result<Entry, String> {
    let services = worker.call("services", json!({}))?;
    let binders: Vec<String> = list(&services["services"])
        .iter()
        .filter(|service| {
            list(&service["methods"]).iter().any(|method| {
                method["name"] == vendetta_protocol::services::BOUND_TOPICS
                    && list(&method["callers"])
                        .iter()
                        .any(|caller| caller == "owner")
            })
        })
        .filter_map(|service| service["name"].as_str().map(str::to_owned))
        .collect();
    let agents = worker.call("list_agents", json!({}))?;
    for agent in list(&agents["agents"]) {
        let (conversation, process) = (
            text(&agent["conversation_key"]),
            text(&agent["process_key"]),
        );
        if conversation.is_empty() || process.is_empty() {
            continue;
        }
        for service in &binders {
            let Ok(answer) = worker.call(
                "service_call",
                json!({"service": service, "method": vendetta_protocol::services::BOUND_TOPICS,
                    "args": {"conversation_key": conversation, "process_key": process}}),
            ) else {
                continue;
            };
            let topics = if answer["topics"].is_array() {
                &answer["topics"]
            } else {
                &answer["result"]["topics"]
            };
            let bound = list(topics).iter().any(|bound| {
                bound["destination"]["thread"] == topic
                    && (bound["platform"] == "app" || bound["destination"]["channel"] == "app")
            });
            if bound {
                return Ok(Entry::Agent {
                    pid: agent_pid(agent),
                    provider: text(&agent["provider"]).to_owned(),
                    pane: text(&agent["pane"]).to_owned(),
                    exited: false,
                });
            }
        }
    }
    Err("That chat's agent isn't running here.".into())
}

/// Sends the page's marks to the agent its root names, worded against the
/// page as the worker holds it now, as the apps' marks are.
fn deliver_marks(
    worker: &Worker,
    plugin: &str,
    page_id: &str,
    drafts: &[Draft],
    message: &str,
) -> Result<String, (String, bool)> {
    let page = page_from(
        worker.call("ui_page", json!({"plugin": plugin, "page": page_id})),
        None,
    )
    .map_err(|error| (format!("Nothing was sent: {error}"), true))?
    .ok_or_else(|| {
        (
            "That page is gone; open it and mark it again.".to_owned(),
            true,
        )
    })?;
    let chat = page
        .nodes
        .get(&page.root)
        .and_then(|root| root["chat_key"].as_str())
        .filter(|chat| !chat.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            (
                "This page names no agent for its marks; nothing was sent.".to_owned(),
                true,
            )
        })?;
    let marks = diffs::page_marks(plugin, page_id, drafts);
    let resolved = page_marks::resolve(&marks, |_, _| Ok(page.clone()))
        .map_err(|error| (format!("Not sent: {error}."), true))?;
    let prompt = page_marks::prompt(Some(message), &resolved.block);
    let listed = worker
        .call("list_agents", json!({}))
        .map_err(|error| (format!("Nothing was sent: {error}"), true))?;
    let agent = list(&listed["agents"])
        .iter()
        .find(|agent| agent["conversation_key"] == chat.as_str())
        .ok_or_else(|| {
            (
                "Its agent isn't running; resume it, then send the marks.".to_owned(),
                true,
            )
        })?;
    let title = match text(&agent["title"]) {
        "" => "the agent",
        title => title,
    };
    let count = drafts.len();
    send_text(worker, text(&agent["id"]), &prompt).map(|_| {
        format!(
            "Sent {count} {} to {title}.",
            if count == 1 { "mark" } else { "marks" }
        )
    })
}

/// The strip over the keys while marks wait: how many, where each is, and
/// the key that sends them.
fn draw_tray(frame: &mut Frame, keys: &Keys, area: Rect, view: &View) {
    let mut spans = vec![Span::styled(
        format!(
            " {} {} ",
            view.drafts.len(),
            if view.drafts.len() == 1 {
                "mark"
            } else {
                "marks"
            }
        ),
        Style::default().fg(dialog::BG).bg(dialog::YELLOW).bold(),
    )];
    for (index, draft) in view.drafts.iter().enumerate() {
        spans.push(Span::styled(
            format!("  {} ", index + 1),
            Style::default().fg(dialog::YELLOW).bold(),
        ));
        spans.push(Span::styled(
            dialog::head(&dialog::one_line(&draft.note), 24),
            Style::default().fg(FG),
        ));
    }
    let hint = format!("  {} send", keys.label(Action::SendMarks));
    let room = usize::from(area.width).saturating_sub(dialog::width(&hint));
    let line = Line::from(spans);
    let line = if line.width() > room {
        Line::from(Span::styled(
            dialog::head(&line.to_string(), room),
            Style::default().fg(FG),
        ))
    } else {
        line
    };
    frame.render_widget(Paragraph::new(line), area);
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::default().fg(MUTED))).right_aligned(),
        area,
    );
}

/// The note being written, at the bottom: where it marks, then the note.
fn draw_composer(
    frame: &mut Frame,
    keys: &Keys,
    area: Rect,
    composer: &Composer,
    view: Option<&View>,
) {
    if area.height < 4 {
        return;
    }
    let number = composer.draft.map_or_else(
        || view.map_or(1, |view| view.drafts.len() + 1),
        |index| index + 1,
    );
    let room = usize::from(area.width.saturating_sub(4));
    let lines = plugin_page::wrap(&composer.text, room.max(8));
    let height = (lines.len() as u16 + 3).min(area.height).max(4);
    let rect = Rect {
        y: area.bottom() - height,
        height,
        ..area
    };
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(dialog::YELLOW))
        .title(Span::styled(
            format!(
                " Mark {number} · {} ",
                dialog::head(&composer.place, room.saturating_sub(10))
            ),
            Style::default().fg(dialog::YELLOW).bold(),
        ))
        .title_bottom(
            Line::from(Span::styled(
                format!(
                    " {} keep{} · {} cancel ",
                    keys.typing_label(Action::Confirm),
                    if composer.draft.is_some() {
                        " (empty deletes it)"
                    } else {
                        ""
                    },
                    keys.typing_label(Action::Cancel)
                ),
                Style::default().fg(MUTED),
            ))
            .right_aligned(),
        )
        .style(Style::default().bg(dialog::BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let mut shown: Vec<Line> = if composer.text.is_empty() {
        vec![Line::styled(
            " Note for the agent",
            Style::default().fg(MUTED),
        )]
    } else {
        lines
            .into_iter()
            .map(|line| Line::styled(format!(" {line}"), Style::default().fg(FG)))
            .collect()
    };
    if let Some(last) = shown.last_mut() {
        if composer.text.is_empty() {
            *last = Line::from(vec![
                Span::styled(" █", Style::default().fg(BLUE)),
                Span::styled("Note for the agent", Style::default().fg(MUTED)),
            ]);
        } else {
            last.spans
                .push(Span::styled("█", Style::default().fg(BLUE)));
        }
    }
    let skip = shown.len().saturating_sub(usize::from(inner.height));
    frame.render_widget(Paragraph::new(shown.split_off(skip)), inner);
}

/// The marks to send, numbered, and the owner's message with them.
fn draw_sending(frame: &mut Frame, keys: &Keys, sending: &Sending, view: &View) {
    let screen = frame.area();
    let width = dialog::width_for(screen.width, 96);
    let room = usize::from(width.saturating_sub(8));
    let mut lines = Vec::new();
    for (index, draft) in view.drafts.iter().enumerate() {
        let selected = sending.selected == index;
        let marker = Span::styled(if selected { "▌" } else { " " }, Style::default().fg(BLUE));
        let place = Screen::place(view, &draft.node, draft.line, draft.end_line);
        let head = Line::from(vec![
            marker.clone(),
            Span::styled(
                format!(" {} ", index + 1),
                Style::default().fg(dialog::BG).bg(dialog::YELLOW).bold(),
            ),
            Span::styled(
                format!(" {}", dialog::head(&place, room)),
                Style::default().fg(MUTED),
            ),
        ]);
        let note = Line::from(vec![
            marker,
            Span::styled(
                format!("    {}", dialog::head(&dialog::one_line(&draft.note), room)),
                Style::default().fg(FG),
            ),
        ]);
        for line in [head, note] {
            lines.push(if selected {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
    }
    lines.push(Line::default());
    let on_message = sending.selected >= view.drafts.len();
    let message = if sending.text.is_empty() && !on_message {
        Span::styled("Message (optional)", Style::default().fg(MUTED))
    } else {
        Span::styled(
            dialog::tail(&sending.text, room).to_owned(),
            Style::default().fg(FG),
        )
    };
    lines.push(Line::from(vec![
        Span::styled(
            if on_message { "▌" } else { " " },
            Style::default().fg(BLUE),
        ),
        Span::styled(" Message ", Style::default().fg(MUTED)),
        message,
        Span::styled(
            if on_message && sending.sending.is_none() {
                "█"
            } else {
                ""
            },
            Style::default().fg(BLUE),
        ),
    ]));
    let count = view.drafts.len();
    let title = format!("Send {count} {}", if count == 1 { "mark" } else { "marks" });
    let height = (lines.len() as u16 + 5).min(screen.height);
    let inner = dialog::modal(frame, &title, width, height);
    let [list_area, hints] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
    let at = (sending.selected.min(count) * 2) as u16;
    let scroll = at.saturating_sub(list_area.height.saturating_sub(3));
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list_area);
    let hint = if sending.sending.is_some() {
        Line::styled("Sending…", Style::default().fg(MUTED))
    } else if on_message {
        dialog::hints(&[
            (keys.typing_label(Action::Confirm), "send"),
            (keys.label(Action::Up), "the marks"),
            (keys.typing_label(Action::Cancel), "close"),
        ])
    } else {
        dialog::hints(&[
            (keys.typing_label(Action::Confirm), "edit"),
            ("Delete".to_owned(), "delete"),
            ("Ctrl+s".to_owned(), "send"),
            (keys.typing_label(Action::Cancel), "close"),
        ])
    };
    frame.render_widget(Paragraph::new(hint), hints);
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
    let flat = dialog::one_line(&prompt.text);
    let shown = dialog::tail(&flat, room);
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
            Item::Plugin(..) | Item::Chat(_) => String::new(),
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
fn draw_help(frame: &mut Frame, keys: &Keys, pages: &[(String, String)]) {
    let mut rows: Vec<(String, &str)> = vec![
        (
            [Action::Up, Action::Down, Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "Move along a lane's cards and between lanes, or to what lies that way; on a page without lanes, through its rows and a diff's lines",
        ),
        (
            keys.label(Action::Confirm),
            "Open the selected agent's pane, restore an ended one, or follow what is selected",
        ),
        (
            "1-9".to_owned(),
            "Answer the selected card's question, approval, or request for a secret",
        ),
        (keys.label(Action::Search), "Search the page; Esc clears it"),
        (
            keys.label(Action::ToggleBranch),
            "Open or close the selected manager's team beneath its card, or a folded section",
        ),
        (
            keys.label(Action::OpenChat),
            "Open the chat the selected row names, such as an app in use's agent",
        ),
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
        (
            [Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "On a diff's file: fold it, open it",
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
    let mut rows: Vec<(String, String)> = rows
        .into_iter()
        .map(|(key, description)| (key, description.to_owned()))
        .collect();
    // The plugins' pages by their letters.
    rows.extend(pages.iter().cloned());
    dialog::keys_overlay(
        frame,
        "Overview keys",
        &rows,
        "Mouse: click selects and opens, a second click opens a card; right-click a card for its actions; the wheel moves the selection.",
    );
}

mod forward;
mod links;
#[cfg(test)]
mod tests;

/// An ask's masked field: who asks for what, then a dot per character typed.
fn draw_answer(frame: &mut Frame, keys: &Keys, request: &SecretRequest, typed: usize) {
    use ratatui::widgets::Paragraph;
    let label = request.ask.as_ref().map_or("", |ask| ask.label.as_str());
    let who = match &request.requester {
        vendetta_protocol::secrets::Actor::Agent(agent) => agent
            .title
            .as_deref()
            .map_or("An agent".to_owned(), |title| {
                format!("Agent “{}”", dialog::one_line(title))
            }),
        _ => "An agent".to_owned(),
    };
    let screen = frame.area();
    let width = dialog::width_for(screen.width, 64);
    let inner_width = usize::from(width.saturating_sub(4));
    let mut lines: Vec<Line> = crate::plugin_page::wrap(
        &format!(
            "{who} asks you for this. It goes to the agent's command alone; the agent never sees it."
        ),
        inner_width,
    )
    .into_iter()
    .map(|line| Line::styled(line, Style::default().fg(dialog::FG)))
    .collect();
    if let Some(origin) = request.ask.as_ref().and_then(|ask| ask.origin.as_deref()) {
        lines.push(Line::styled(
            format!("Typed into {}", dialog::one_line(origin)),
            Style::default().fg(dialog::MUTED),
        ));
    }
    lines.push(Line::default());
    let dots = "•".repeat(typed.min(inner_width.saturating_sub(3)));
    lines.push(
        Line::from(vec![
            Span::styled("▌", Style::default().fg(dialog::BLUE)),
            Span::styled(dots, Style::default().fg(dialog::FG)),
            Span::styled("█", Style::default().fg(dialog::BLUE)),
        ])
        .style(Style::default().bg(dialog::SURFACE)),
    );
    let height = (lines.len() as u16 + 4).min(screen.height);
    let title = format!(
        "“{}”",
        dialog::head(&dialog::one_line(label), inner_width.saturating_sub(2))
    );
    let inner = dialog::modal(frame, &title, width, height);
    let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(lines), areas[0]);
    let hints = [
        (keys.label(Action::Confirm), "send"),
        ("Ctrl+U".to_owned(), "clear"),
        (keys.label(Action::Cancel), "cancel"),
    ];
    frame.render_widget(Paragraph::new(dialog::hints(&hints)), areas[1]);
}
