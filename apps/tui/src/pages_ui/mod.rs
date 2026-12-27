//! The plugins' pages in the chooser: the overview (`w`, or `--overview`
//! from the terminals' key) is the `nav` page a plugin makes home, the
//! dashboard's, and the other `nav` pages sit beside it as tabs. Each is
//! drawn by [`crate::plugin_page`] from what the worker holds
//! (`ui_contributions`, `ui_page`, `ui` events); its actions go through
//! `ui_call`. An agent card is the chooser's own: open, message, answer,
//! interrupt, and the tree's stop, close, rename, schedule, and mute.
use crate::{
    approvals::{Reading, Request},
    dialog,
    keys::Action,
    plugin_page::{self, Look, On, View},
};
use chrono::Utc;
use ratatui::prelude::Rect;
use serde_json::Value;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
use vendetta_kit::ui::{Filter, Page};
use vendetta_protocol::secrets::{RequestsAnswer, SecretRequest};
use vendetta_ui_common::icons::IconSet;
use vendetta_ui_common::team;

mod actions;
mod draw;
mod forward;
mod input;
mod links;
mod marks;
mod secrets;
#[cfg(test)]
mod tests;
mod worker;

pub(in crate::pages_ui) use actions::agent_pid;
#[cfg(test)]
pub(in crate::pages_ui) use actions::chat_agent;
#[cfg(test)]
pub(crate) use actions::menu_items;
#[cfg(test)]
pub(in crate::pages_ui) use secrets::{HOLD, RETRY};
pub(in crate::pages_ui) use secrets::{RESTORE, requests_nav};
#[cfg(test)]
pub(in crate::pages_ui) use worker::page_from;
pub(in crate::pages_ui) use worker::{Worker, watch};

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

impl Nav {
    fn opens_home(&self) -> bool {
        self.home && self.on["page"].is_string()
    }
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

/// The chooser's own pages (the secret requests), by this plugin name.
const LOCAL: &str = "";

/// A plugin call on its way: whose, the switch it flips, and its answer.
type Call = (
    String,
    Option<String>,
    mpsc::Receiver<Result<Value, String>>,
);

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
    secrets: Option<RequestsAnswer>,
    error: Option<String>,
}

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
    /// The person who shares its project, and their display name.
    person: Option<String>,
    by: Option<String>,
}

impl Chosen {
    /// What the lists call its project.
    fn project_title(&self) -> String {
        vendetta_app_wire::project_title(&self.project, self.by.as_deref())
    }
}

/// What a card's answer keys send: one question's options, or an approval.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answers {
    Question {
        question: String,
        item: String,
        options: Vec<String>,
    },
    Approval(Box<Request>),
    /// More than one pick answers it: in its terminal.
    Elsewhere,
}

/// How an answer sent from a card went.
struct Answered {
    key: String,
    conversation: String,
    result: Result<String, String>,
    /// What its card takes next while the agent waits on another approval.
    next: Option<Answers>,
}

impl Answers {
    fn labels(&self) -> Vec<String> {
        match self {
            Self::Question { options, .. } => options.clone(),
            Self::Approval(request) => {
                // One no line can say is read in full first.
                let more = if request.line.is_none() { "…" } else { "" };
                vec![
                    format!("Approve {}{more}", request.call.tool),
                    "Deny".into(),
                ]
            }
            Self::Elsewhere => Vec::new(),
        }
    }
}

/// An approval its card could not say whole, read in full before it is allowed.
struct Allowing {
    agent: Chosen,
    request: Request,
    reading: Reading,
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

/// The filter's options in a list: each facet's label, then its options.
/// A card's actions, in the apps' order with Interrupt first: the chooser's
/// own, each its key's action, then the plugin's.
const MENU: [(Action, &str); 11] = [
    (Action::Interrupt, "Interrupt"),
    (Action::Confirm, "Open its pane"),
    (Action::Prompt, "Message"),
    (Action::Rename, "Rename"),
    (Action::Schedule, "Schedule"),
    (Action::ProjectColor, "Project color…"),
    (Action::Pin, "Pin or unpin"),
    (Action::Mute, "Mute or unmute"),
    (Action::Restart, "Restart"),
    (Action::Stop, "Stop"),
    (Action::Close, "Close its terminal"),
];

/// A menu item: the chooser's action, an agent's project action, or the
/// plugin's by its place among the node's `actions`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Own(Action),
    OpenProject(String),
    NewAgent(String),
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

const SWATCH_ROW: u8 = 6;

/// A project's colour picker.
struct Picker {
    project: String,
    person: Option<String>,
    current: u8,
    selected: u8,
}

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
    /// The page shown stands in for a home page no plugin offers yet, and
    /// nothing was pressed on it since: the home page opens once it comes.
    stands_in: bool,
    colors: HashMap<(String, Option<String>), u8>,
    teams: team::Roster,
    /// The focused card's answers, read from its agent, by its node.
    answers: Option<(String, Result<Answers, String>)>,
    /// Its agent's state and when it last changed, as they were read; none
    /// where what was read was not taken.
    read_as: Option<(Value, Value)>,
    /// When its request last couldn't be read again.
    read_failed: Option<Instant>,
    reading: Option<(String, mpsc::Receiver<Result<Answers, String>>)>,
    answering: Option<mpsc::Receiver<Answered>>,
    allowing: Option<Allowing>,
    answered: HashMap<String, Instant>,
    /// The plugin calls waiting: whose, the switch they flip, and their
    /// answer.
    calls: Vec<Call>,
    /// The plugins' `nav` entries, before the chooser's own tabs.
    plugin_navs: Vec<Nav>,
    asking: Option<Asking>,
    /// Enter on an ask's multiline field: the chooser steps aside for the
    /// owner's editor on its text (`take_edit`, `edited`).
    edit_wanted: bool,
    /// The open secrets requests, each asking agent's oldest on its card.
    secrets: Vec<SecretRequest>,
    /// What the last read of them says it left out.
    missing: Vec<String>,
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
    /// A confirmation being read whole before the yes: its request.
    confirming: Option<(SecretRequest, Reading)>,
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
            stands_in: false,
            colors: HashMap::new(),
            teams: team::Roster::default(),
            answers: None,
            read_as: None,
            read_failed: None,
            reading: None,
            answering: None,
            allowing: None,
            answered: HashMap::new(),
            calls: Vec::new(),
            plugin_navs: Vec::new(),
            asking: None,
            edit_wanted: false,
            secrets: Vec::new(),
            asks: HashMap::new(),
            vaults: HashMap::new(),
            decided: HashMap::new(),
            missing: Vec::new(),
            deciding: None,
            vault_menu: None,
            changed: HashMap::new(),
            always: None,
            confirming: None,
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
                self.renav();
                self.chat_items = chat_items(&listed);
                let came = self.stands_in && self.navs.iter().any(Nav::opens_home);
                if self.shown.is_none() || self.gone || came {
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
                let shown = std::mem::take(&mut self.secrets);
                let secrets = crate::secrets_ui::kept(secrets, shown, vendetta_protocol::now_ms());
                self.missing = crate::secrets_ui::missing(&secrets);
                self.secrets = secrets.requests;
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
            let key = key.clone();
            self.reading = None;
            self.take_answers(key, answers);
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
        if let Some(Ok(answered)) = self.answering.as_ref().map(mpsc::Receiver::try_recv) {
            self.answering = None;
            let failed = answered.result.is_err();
            self.status = Some(match answered.result {
                Ok(notice) => (notice, false),
                Err(error) => (error, true),
            });
            match answered.next {
                // Its card takes the next at once, and no key until it can be read.
                Some(next) => {
                    self.hold(answered.conversation);
                    self.answers = Some((answered.key, Ok(next)));
                }
                None if failed => {}
                None => {
                    self.answered.insert(answered.key, Instant::now());
                    self.answers = None;
                }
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
        self.read_answers();
        None
    }

    /// Takes what the focused card's agent was read to wait for. Where that is another request
    /// than the card showed, no key answers it until it can be read.
    fn take_answers(&mut self, key: String, answers: Result<Answers, String>) {
        // One being read in full, or answered, stays what it is, and so does one that couldn't be
        // read again: an answer to what closed meanwhile is refused. Each is read once more, then
        // or in a while, and so is a first read that failed.
        let shown = self.answers.as_ref().filter(|(at, _)| *at == key);
        let busy = shown.is_some() && (self.allowing.is_some() || self.answering.is_some());
        let good = shown.is_some_and(|(_, was)| was.is_ok());
        let failed = answers.is_err();
        if failed || busy {
            self.read_as = None;
            self.read_failed = failed.then(Instant::now);
        }
        if busy || (failed && good) {
            return;
        }
        let id = |answers: &Result<Answers, String>| match answers {
            Ok(Answers::Approval(request)) => Some(request.id.clone()),
            Ok(Answers::Question { question, .. }) => Some(question.clone()),
            _ => None,
        };
        let another = shown.is_some_and(|(_, was)| id(was) != id(&answers));
        if another
            && let Some(agent) = self.chosen()
            && agent.key == key
        {
            self.hold(agent.conversation_key);
        }
        self.answers = Some((key, answers));
    }

    /// The conversation's card changed now: it takes no key for a moment.
    fn hold(&mut self, conversation: String) {
        let asks = self.changed.remove(&conversation);
        let asks = asks.and_then(|(request, _)| request);
        self.changed.insert(conversation, (asks, Instant::now()));
    }

    /// The home page: the first `nav` entry a plugin made home, else the
    /// first with a page.
    fn open_home(&mut self) {
        self.back.clear();
        let home = self
            .navs
            .iter()
            .find(|nav| nav.opens_home())
            .or_else(|| {
                self.navs
                    .iter()
                    .find(|nav| nav.on["page"].is_string() && nav.plugin != LOCAL)
            })
            .cloned();
        match home {
            Some(nav) => {
                self.show(&nav.plugin, text(&nav.on["page"]));
                self.stands_in = !nav.opens_home();
            }
            None => {
                self.shown = None;
                self.view = None;
                self.gone = false;
                *self.wanted.lock().unwrap() = None;
            }
        }
    }

    fn show(&mut self, plugin: &str, page: &str) {
        self.stands_in = false;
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
        if shown.plugin == LOCAL {
            *self.wanted.lock().unwrap() = None;
            self.view = Some(View::new(self.local_page(), Filter::default()));
            return;
        }
        *self.wanted.lock().unwrap() = Some(shown);
        let _ = self.refresh.try_send(());
    }

    /// The tabs: the plugins' pages, then the notice of open secret
    /// requests; a page of the chooser's own shown is built again.
    fn renav(&mut self) {
        self.navs = self.plugin_navs.clone();
        let asking = self.requests_open();
        if asking > 0 {
            self.navs.push(requests_nav(asking));
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.plugin == LOCAL)
        {
            let page = self.local_page();
            if let Some(view) = &mut self.view {
                view.set_page(page);
            }
        }
    }

    /// The plugin whose page is shown.
    #[cfg(test)]
    pub(crate) fn shown_plugin(&self) -> Option<&str> {
        self.shown.as_ref().map(|shown| shown.plugin.as_str())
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
            (Some((key, Ok(answers))), Some(focus)) if *key == focus => Some(answers),
            _ => None,
        };
        let request = match answers {
            Some(Answers::Approval(request)) => Some(&**request),
            _ => None,
        };
        Look {
            icons,
            now: Utc::now(),
            teams: &self.teams,
            colors: &self.colors,
            answers: answers.map(Answers::labels),
            request,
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
            by: agent["shared"]["by"].as_str().map(str::to_owned),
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

    // MARK: Drawing

    /// Once drawn, selects the page's first card or notice while nothing is
    /// selected.
    pub(crate) fn settle(&mut self) {
        if let Some(view) = self.view.as_mut() {
            view.settle();
            view.settle_top();
        }
    }
}
