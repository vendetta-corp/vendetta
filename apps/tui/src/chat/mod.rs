//! The chooser's Chats view: a client of the app plugin's WebSocket, as the
//! web and iOS apps are, over the shared kit's chat engine. The list of chats
//! on the left (`list`), the open chat on the right (`transcript`, `cards`,
//! `composer`), one at a time on compact terminals. Only drawing and keys are
//! the terminal's own; `model` holds the state, `session` the link.
pub(crate) mod actions;
pub(crate) mod attach;
mod attaching;
pub(crate) mod cards;
pub(crate) mod chat_actions;
pub(crate) mod composer;
mod drafts;
pub(crate) mod editor;
pub(crate) mod find;
pub(crate) mod help;
pub(crate) mod images;
pub(crate) mod keymap;
pub(crate) mod list;
pub(crate) mod markdown;
pub(crate) mod model;
pub(crate) mod nav;
mod queue;
pub(crate) mod reader;
mod reading;
pub(crate) mod session;
pub(crate) mod transcript;
pub(crate) mod usage;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use model::{Changed, Model};
use ratatui::{
    prelude::*,
    widgets::{Clear, Paragraph, Wrap},
};
use session::{Link, Plan, Session};
use std::collections::HashSet;
use std::sync::mpsc;
use unicode_width::UnicodeWidthStr;
use vendetta_app_wire::TopicHistory;
use vendetta_kit::models::{AgentState, Topic};
use vendetta_kit::{mentions, waiting};
use vendetta_ui_common::icons::{Icon, IconSet};

use crate::dialog::{FG, MUTED, RED, YELLOW};
use composer::{Composer, ComposerAction};
use keymap::{ChatAction, ChatKeys};

/// Where the keys go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Focus {
    #[default]
    List,
    /// The open chat's transcript: selection, scrolling, cards.
    Chat,
    Composer,
    /// Typing the list's search.
    Search,
}

/// A question over the view.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Dialog {
    Rename {
        topic: String,
        name: String,
    },
    /// Ctrl+F: a file's path, Tab completing it from `matches`.
    Attach {
        input: String,
        matches: Vec<String>,
    },
    Delete {
        topics: Vec<String>,
    },
    Stop {
        topic: String,
    },
    Queue(queue::QueueDialog),
    /// Usage & context of a chat's agent.
    Usage(usage::UsageDialog),
    /// The chat's picture: an emoji or an image's path typed; empty removes it.
    Picture {
        topic: String,
        input: String,
    },
    /// The chat's managers: those it has, checked, then the agents that could be.
    Managers(chat_actions::Managers),
    /// A chat menu action that asks first: its words, then the request.
    Confirm {
        topic: String,
        title: String,
        body: String,
        action: &'static str,
        args: serde_json::Value,
        done: String,
    },
}

/// What the chooser does for a key the view handed back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    /// New agent, in this project and folder, as the switcher's `n`.
    NewAgent {
        project: String,
        cwd: String,
    },
    /// The open chat's agent's terminal pane: its conversation's hash, its
    /// fleet key, and the worker it runs on when another's.
    Terminal {
        conversation: Option<String>,
        fleet_key: Option<String>,
        worker: Option<String>,
    },
    Switcher,
    /// Back to the agents, Chats kept, the open chat's agent selected: its
    /// conversation's hash and fleet key, none with no chat open.
    Hide {
        chat: Vec<String>,
    },
    History,
    Overview,
    Tasks,
    Calendar,
    Schedules,
    People,
    Settings,
    /// A key of the list's, which the preview's chat has none of: the
    /// Chats view takes it.
    ToChats(KeyEvent),
    /// The team model and effort of the agent this chat is, as the
    /// switcher's dialog sets them.
    TeamChoices {
        conversation: Option<String>,
        fleet_key: Option<String>,
        /// The chat's name, the dialog's title.
        name: String,
    },
    /// A plugin's page, on the Overview.
    Page {
        plugin: String,
        page: String,
    },
}

enum Start {
    /// Reading where to connect, off the UI thread.
    Planning(mpsc::Receiver<Plan>),
    /// Nothing to connect to: why, since when, and the read trying again.
    Off(Off),
    Live(Session),
    /// Tests: frames stay in the model's outbox.
    #[cfg(test)]
    Detached,
}

/// Chats with nothing to connect to, read again every `RETRY` and on Ctrl+R:
/// a worker restarting or a refused pairing passes.
struct Off {
    why: String,
    since: std::time::Instant,
    again: Option<mpsc::Receiver<Plan>>,
}

/// How long Chats waits before reading where to connect again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(5);

impl Off {
    fn new(why: String) -> Self {
        Self {
            why,
            since: std::time::Instant::now(),
            again: None,
        }
    }

    /// What Chats says: why, in the owner's words, and that it tries again.
    fn words(&self, retry: &str) -> String {
        format!(
            "{}\n\nTrying again every few seconds; {retry} tries now.",
            plain(&self.why)
        )
    }
}

/// A refusal in words the owner acts on, its codes dropped.
fn plain(why: &str) -> String {
    if why.contains("owner_only") {
        return "Chats pairs only from a terminal you can see: this chooser's window is hidden \
                from every client. Show its window."
            .into();
    }
    why.to_owned()
}

/// Reads where to connect off the UI thread; `wake` when it is known.
fn planning(wake: Option<mpsc::SyncSender<()>>) -> mpsc::Receiver<Plan> {
    crate::background(move || {
        let plan = session::plan();
        if let Some(wake) = wake {
            let _ = wake.try_send(());
        }
        plan
    })
}

/// The open chat's transcript, kept until its chat, width, or view changes.
struct Drawn {
    topic: String,
    width: u16,
    generation: u64,
    transcript: transcript::Transcript,
    /// The window cut older held messages off.
    earlier: bool,
}

pub(crate) struct ChatView {
    start: Start,
    pub model: Model,
    keys: ChatKeys,
    /// Alt+Shift+E asked for the owner's editor; the loop runs it.
    edit_wanted: bool,
    /// `[tui] chat_width`.
    chat_width: usize,
    filter: list::Filter,
    rows: Vec<list::Row>,
    selected: usize,
    focus: Focus,
    composer: Composer,
    /// The chat the composer's text is the draft of.
    composer_topic: Option<String>,
    /// A page letter typed, waiting for its digit.
    page: Option<char>,
    /// When each chat was first drawn running, for its working clock.
    running_seen: std::collections::HashMap<String, i64>,
    /// `g` pressed: the next letter opens a plugin page.
    going: bool,
    /// The chat open before the open one: Back opens it.
    previous_chat: Option<String>,
    /// The last key the list took, and whether its rows hold an order a
    /// frame changed since.
    list_key_at: Option<std::time::Instant>,
    held: bool,
    help: bool,
    /// How far down the shortcuts overlay is scrolled.
    help_scroll: usize,
    /// A message's actions (`.`), its full text, and find in the chat.
    menu: Option<actions::Menu>,
    /// The open chat's actions, Alt+.
    chat_menu: Option<chat_actions::Menu>,
    /// The plugin pages' letters given so far, kept as the chooser's choice;
    /// read when first wanted.
    reader: Option<reader::Reader>,
    find: Option<find::Find>,
    /// A message to scroll to and select once the transcript is drawn.
    reveal: Option<String>,
    /// Tests: what was put on the clipboard.
    #[cfg(test)]
    copied: Vec<String>,
    dialog: Option<Dialog>,
    /// Chats picked with `x`, for Delete.
    picked: HashSet<String>,
    /// Bumped whenever the open chat's transcript must be built again.
    generation: u64,
    drawn: Option<Drawn>,
    /// The transcript's height when last drawn.
    height: usize,
    /// Where the transcript and the list were last drawn, for the wheel.
    transcript_area: Rect,
    list_area: Rect,
    /// The preview's keys: in the message box's place while it is idle,
    /// and on its top rule while it is written in.
    panel_hint: Option<(String, String)>,
    wake: Option<mpsc::SyncSender<()>>,
    /// This worker's id in its coordinator's fleet, which wraps its
    /// conversations' keys there.
    own_worker: Option<String>,
    /// The toast shown and since when: it goes after `TOAST`, or `WARNING`
    /// for a warning, as the apps' toasts do.
    toast_shown: Option<((String, bool), std::time::Instant)>,
    /// Drafts kept across runs, by their chats' keys.
    drafts: drafts::Drafts,
    /// Photos and chips drawn inline where the terminal draws images.
    images: images::Images,
    /// Ctrl+V's clipboard read, off the loop.
    clipboard: Option<mpsc::Receiver<Result<attach::Clip, String>>>,
}

/// How long a toast stays; a warning, longer.
const TOAST: std::time::Duration = std::time::Duration::from_secs(4);
/// How long after a key in the list its rows keep their order, so a digit
/// opens the chat it named a moment ago; tests set `VENDETTA_TEST_LIST_HOLD_MS`.
fn hold() -> std::time::Duration {
    static HOLD: std::sync::OnceLock<std::time::Duration> = std::sync::OnceLock::new();
    *HOLD.get_or_init(|| {
        std::time::Duration::from_millis(
            std::env::var("VENDETTA_TEST_LIST_HOLD_MS")
                .ok()
                .and_then(|ms| ms.parse().ok())
                .unwrap_or(1500),
        )
    })
}
const WARNING: std::time::Duration = std::time::Duration::from_secs(9);

/// Makes the web links shown OSC 8 hyperlinks, a cell at a time so any
/// cell the terminal redraws alone stays one: terminals that read them open
/// the link on a click, the rest ignore them. `origin` is which transcript
/// line each of `area`'s rows shows.
fn hyperlinks(
    buffer: &mut ratatui::buffer::Buffer,
    area: Rect,
    origin: &[Option<usize>],
    links: &[transcript::LinkHit],
) {
    use ratatui::buffer::CellDiffOption;
    use std::hash::{Hash, Hasher};
    for (row, line) in origin.iter().enumerate().take(area.height as usize) {
        let Some(line) = line else { continue };
        for link in links.iter().filter(|link| link.line == *line) {
            // Control characters would end the sequence early.
            if link.url.chars().any(char::is_control) {
                continue;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            link.url.hash(&mut hasher);
            let open = format!("\x1b]8;id={:x};{}\x1b\\", hasher.finish() as u32, link.url);
            let y = area.y + row as u16;
            for column in link.columns.clone() {
                let Ok(x) = u16::try_from(column) else { break };
                if x >= area.width {
                    break;
                }
                let Some(cell) = buffer.cell_mut((area.x + x, y)) else {
                    break;
                };
                let symbol = cell.symbol().to_owned();
                // The rest of a wide character.
                if symbol.is_empty() {
                    continue;
                }
                let width = unicode_width::UnicodeWidthStr::width(symbol.as_str()).max(1) as u16;
                cell.set_symbol(&format!("{open}{symbol}\x1b]8;;\x1b\\"));
                cell.set_diff_option(CellDiffOption::ForcedWidth(
                    std::num::NonZeroU16::new(width).expect("at least one"),
                ));
            }
        }
    }
}

use vendetta_protocol::now_ms_i64 as now_ms;

impl ChatView {
    /// Starts reading where to connect; the link follows on its own thread.
    pub(crate) fn new(config: &crate::config::Config, wake: Option<mpsc::SyncSender<()>>) -> Self {
        let mut view = Self::with(
            Start::Planning(planning(wake.clone())),
            Model::new(None),
            config,
            wake,
        );
        view.drafts = drafts::Drafts::of_state();
        view
    }

    fn with(
        start: Start,
        model: Model,
        config: &crate::config::Config,
        wake: Option<mpsc::SyncSender<()>>,
    ) -> Self {
        Self {
            start,
            model,
            keys: config.keys.chat.clone(),
            edit_wanted: false,
            chat_width: config.chat_width.into(),
            filter: list::Filter::default(),
            rows: Vec::new(),
            selected: 0,
            focus: Focus::List,
            composer: Composer::new(),
            composer_topic: None,
            page: None,
            running_seen: std::collections::HashMap::new(),
            going: false,
            previous_chat: None,
            list_key_at: None,
            held: false,
            help: false,
            help_scroll: 0,
            menu: None,
            chat_menu: None,
            reader: None,
            find: None,
            reveal: None,
            #[cfg(test)]
            copied: Vec::new(),
            dialog: None,
            picked: HashSet::new(),
            toast_shown: None,
            drafts: drafts::Drafts::default(),
            generation: 0,
            drawn: None,
            height: 0,
            transcript_area: Rect::default(),
            list_area: Rect::default(),
            panel_hint: None,
            images: images::Images::new(wake.clone()),
            wake,
            own_worker: None,
            clipboard: None,
        }
    }

    /// Takes what the link reported and writes what the model asked to send;
    /// true when something changed to draw.
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = Changed::default();
        let plan = match &mut self.start {
            Start::Planning(planning) => match planning.try_recv() {
                Ok(plan) => Some(plan),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Plan::Failed(
                    "Reading the app plugin's endpoint failed.".into(),
                )),
            },
            Start::Off(off) => {
                if off.again.is_none() && off.since.elapsed() >= RETRY {
                    off.again = Some(planning(self.wake.clone()));
                }
                match off.again.as_ref().map(mpsc::Receiver::try_recv) {
                    Some(Ok(plan)) => Some(plan),
                    Some(Err(mpsc::TryRecvError::Disconnected)) => {
                        off.again = None;
                        off.since = std::time::Instant::now();
                        None
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        match plan {
            Some(Plan::Ready(settings)) => {
                self.own_worker.clone_from(&settings.own_worker);
                let session = Session::start(settings, self.wake.clone());
                self.model = Model::new(Some(session.resume.clone()));
                self.model.pins = serde_json::from_value(crate::ui::remembered_value("chat_pins"))
                    .unwrap_or_default();
                self.start = Start::Live(session);
                changed.link = true;
            }
            Some(Plan::Off(why) | Plan::Failed(why)) => {
                changed.link = !matches!(&self.start, Start::Off(off) if off.why == why);
                self.start = Start::Off(Off::new(why));
            }
            None => {}
        }
        if let Start::Live(session) = &self.start {
            // Bounded: the UI thread never spends long on one batch.
            let incoming: Vec<_> = session.incoming.try_iter().take(256).collect();
            for incoming in incoming {
                self.absorb(incoming, &mut changed);
            }
        }
        // Usage & context stays current while it shows.
        if let Some(Dialog::Usage(view)) = &self.dialog {
            let topic = view.topic.clone();
            if self.model.online()
                && self
                    .model
                    .infos
                    .get(&topic)
                    .is_none_or(|i| now_ms() - i.asked_ms >= usage::REREAD_MS)
            {
                self.model.read_info(&topic);
            }
        }
        let delivered = self.deliver();
        self.settle(changed) || delivered
    }

    fn absorb(&mut self, incoming: session::Incoming, changed: &mut Changed) {
        let applied = self.model.apply(incoming);
        if applied.open {
            self.generation += 1;
        }
        changed.list |= applied.list;
        changed.open |= applied.open;
        changed.link |= applied.link;
    }

    /// Sends what the model asked to and keeps the list and read markers up
    /// with what changed; true when something changed to draw.
    fn settle(&mut self, mut changed: Changed) -> bool {
        self.flush();
        if changed.any() {
            self.refresh_menu();
        }
        // A restart refused as busy asks before forcing it, as Ctrl+r does.
        if let Some(topic) = self.model.force_restart.take() {
            self.dialog = Some(Dialog::Confirm {
                args: serde_json::json!({"topic": topic, "force": true}),
                topic,
                title: "Force restart?".into(),
                body: vendetta_kit::restart::FORCE_RESTART_PROMPT.into(),
                action: "restart",
                done: "Restarted".into(),
            });
        }
        // A note arrives as a message: its draft goes, wherever it was typed.
        for topic in std::mem::take(&mut self.model.notes_sent) {
            if self.composer_topic.as_deref() == Some(topic.as_str()) {
                self.composer.set_text("");
            }
            self.forget_draft(&topic);
            self.model.ui(&topic).draft.clear();
            self.drafts.save(true);
        }
        if changed.list {
            self.relist();
        } else if self.held && !self.holding() {
            self.held = false;
            self.rebuild();
            changed.list = true;
        }
        // What arrives in the open chat is read while it is at its end,
        // whether or not the owner is typing in it, as the apps do.
        if changed.open && self.at_bottom() {
            self.mark_read();
        }
        changed.any()
    }

    fn flush(&mut self) {
        if let Start::Live(session) = &self.start {
            for frame in self.model.outbox.drain(..) {
                session.send(&frame);
            }
        } else if matches!(self.start, Start::Off(_)) {
            self.model.outbox.clear();
        }
    }

    /// Whether the list's rows keep their order: a key went to it within
    /// [`hold`].
    fn holding(&self) -> bool {
        self.focus == Focus::List && self.list_key_at.is_some_and(|at| at.elapsed() < hold())
    }

    /// The rows again after a frame: while the list holds its order, the
    /// same chats stay where they were; one added or gone lists them anew.
    fn relist(&mut self) {
        if self.holding() {
            let rows = list::rows(&self.model, &self.filter);
            let same =
                rows.len() == self.rows.len() && rows.iter().all(|row| self.rows.contains(row));
            if same {
                self.held = rows != self.rows;
                self.restore_drafts();
                return;
            }
        }
        self.held = false;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.held = false;
        self.restore_drafts();
        let selected = self.rows.get(self.selected).cloned();
        self.rows = list::rows(&self.model, &self.filter);
        if let Some(selected) = selected
            && let Some(index) = self.rows.iter().position(|row| *row == selected)
        {
            self.selected = index;
        }
        self.selected = crate::select::within(self.selected, self.rows.len());
    }

    /// Each chat's unread replies, by its conversation's hash and its fleet
    /// key's, for the switcher's rows.
    pub(crate) fn unread_by_conversation(&self) -> std::collections::HashMap<String, usize> {
        let mut out = std::collections::HashMap::new();
        for topic in self.model.chat.state.topics.values() {
            let unread = self.model.unread(&topic.id);
            if unread == 0 {
                continue;
            }
            for hash in [&topic.conversation, &topic.fleet_key]
                .into_iter()
                .flatten()
            {
                out.insert(hash.clone(), unread);
            }
        }
        out
    }

    /// This worker's id in its coordinator's fleet, once known.
    pub(crate) fn own_worker(&self) -> Option<&str> {
        self.own_worker.as_deref()
    }

    pub(crate) fn open(&self) -> Option<&Topic> {
        self.model.topic(self.model.open.as_deref()?)
    }

    /// The open chat's conversation hashes, by its key and its fleet key:
    /// none with no chat open.
    pub(crate) fn open_hashes(&self) -> Vec<String> {
        self.open()
            .map(|topic| {
                topic
                    .conversation
                    .iter()
                    .chain(topic.fleet_key.iter())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The message to write in the owner's editor, once Alt+Shift+E asked.
    pub(crate) fn take_edit(&mut self) -> Option<String> {
        std::mem::take(&mut self.edit_wanted).then(|| self.composer.text().to_owned())
    }

    /// What came back from the owner's editor: the box's new text, what it
    /// names kept; an editor that failed leaves it as it was.
    pub(crate) fn edited(&mut self, edited: anyhow::Result<Option<String>>) {
        match edited {
            Ok(Some(text)) => {
                let mentioned = self.composer.mentioned().to_vec();
                self.composer.restore(&text, mentioned);
                self.focus = Focus::Composer;
                if let Some(topic) = self.composer_topic.clone() {
                    self.remember_draft(&topic);
                    self.drafts.save(false);
                }
            }
            Ok(None) => {
                self.model.toast = Some((
                    "The editor quit with an error; the message is as it was.".into(),
                    true,
                ));
            }
            Err(error) => self.model.toast = Some((format!("{error:#}"), true)),
        }
        self.generation += 1;
    }

    /// Takes this view's images off the screen while another program has it.
    pub(crate) fn hide_images(&mut self) {
        self.images.clear();
        self.generation += 1;
    }

    /// Opens a chat: its draft in the composer, read, its commands asked for.
    pub(crate) fn open_chat(&mut self, topic: &str) {
        if let Some(open) = self.model.open.clone().filter(|open| open != topic) {
            self.previous_chat = Some(open);
        }
        self.keep_draft();
        self.model.open_chat(topic);
        let ui = self.model.ui(topic);
        let draft = ui.draft.clone();
        let reply = ui.reply_to.clone();
        let mentioned = ui.mentioned.clone();
        self.composer.restore(&draft, mentioned);
        self.composer.reply_to = reply;
        self.composer.answering = false;
        self.composer_topic = Some(topic.to_owned());
        if draft.contains('@') {
            self.model.ask_people(topic);
        }
        self.generation += 1;
        if let Some(index) = self.rows.iter().position(|row| row.topic() == Some(topic)) {
            self.selected = index;
        }
        self.focus = Focus::Chat;
        self.flush();
    }

    fn keep_draft(&mut self) {
        if let Some(topic) = self.composer_topic.take() {
            let text = self.composer.text().to_owned();
            let reply = self.composer.reply_to.clone();
            let mentioned = self.composer.mentioned().to_vec();
            self.remember_draft(&topic);
            self.drafts.save(true);
            let ui = self.model.ui(&topic);
            ui.draft = text;
            ui.reply_to = reply;
            ui.mentioned = mentioned;
        }
    }

    /// Keeps the composer's draft, its reply and what it names, as `topic`'s
    /// for the next run.
    fn remember_draft(&mut self, topic: &str) {
        let draft = drafts::Draft {
            text: self.composer.text().to_owned(),
            reply_to: self.composer.reply_to.clone(),
            mentions: self
                .composer
                .mentioned()
                .iter()
                .map(|m| (m.kind.to_owned(), m.id.clone(), m.name.clone()))
                .collect(),
        };
        if let Some(chat) = self.model.topic(topic) {
            self.drafts.set(drafts::key(chat), draft);
        }
    }

    /// Drops `topic`'s kept draft, as it went.
    fn forget_draft(&mut self, topic: &str) {
        if let Some(chat) = self.model.topic(topic) {
            self.drafts.set(drafts::key(chat), drafts::Draft::default());
        }
    }

    /// Puts the drafts kept from an earlier run into the chats that have none.
    fn restore_drafts(&mut self) {
        if self.drafts.kept.is_empty() {
            return;
        }
        let found: Vec<(String, drafts::Draft)> = self
            .model
            .chat
            .state
            .topics
            .values()
            .filter_map(|t| Some((t.id.clone(), self.drafts.get(&drafts::key(t))?.clone())))
            .collect();
        for (topic, draft) in found {
            let mentioned: Vec<composer::Mention> = draft
                .mentions
                .iter()
                .filter_map(|(kind, id, name)| {
                    Some(composer::Mention {
                        kind: composer::Mention::kind_of(kind)?,
                        id: id.clone(),
                        name: name.clone(),
                        details: Vec::new(),
                    })
                })
                .collect();
            if self.composer_topic.as_deref() == Some(topic.as_str()) {
                if self.composer.text().is_empty() {
                    self.composer.restore(&draft.text, mentioned);
                    self.composer.reply_to = draft.reply_to;
                }
                continue;
            }
            let ui = self.model.ui(&topic);
            if ui.draft.is_empty() {
                ui.draft = draft.text;
                ui.reply_to = draft.reply_to;
                ui.mentioned = mentioned;
            }
        }
    }

    /// Writes the drafts at once, as the chooser closes.
    pub(crate) fn save_drafts(&mut self) {
        if let Some(topic) = self.composer_topic.clone() {
            self.remember_draft(&topic);
        }
        self.drafts.save(true);
    }

    fn close_chat(&mut self) {
        self.keep_draft();
        if let Some(open) = self.model.open.take() {
            self.previous_chat = Some(open);
        }
        self.drawn = None;
        self.focus = Focus::List;
    }

    /// Opens the chat of an agent the switcher names, by its conversation
    /// key, and on a coordinator its worker's id: false when no chat has it yet.
    /// The chat of the conversation `key` names, when the app lists it.
    fn conversation_topic(&self, key: &str) -> Option<String> {
        let hashes = conversation_hashes(key, self.own_worker.as_deref());
        self.model
            .chat
            .state
            .topics
            .values()
            .find(|t| {
                hashes.iter().any(|hash| {
                    t.conversation.as_deref() == Some(hash) || t.fleet_key.as_deref() == Some(hash)
                })
            })
            .map(|t| t.id.clone())
    }

    /// Marks the chat of the conversation `key` names as read: false when
    /// the app doesn't list it.
    pub(crate) fn mark_conversation_read(&mut self, key: &str) -> bool {
        let Some(topic) = self.conversation_topic(key) else {
            return false;
        };
        self.model.mark_read(&topic);
        self.flush();
        true
    }

    /// Marks every chat as read.
    pub(crate) fn mark_all_read(&mut self) {
        self.model.mark_all_read();
        self.flush();
    }

    pub(crate) fn open_conversation(&mut self, key: &str) -> bool {
        let found = self.conversation_topic(key);
        match found {
            Some(topic) => {
                self.open_chat(&topic);
                true
            }
            None => {
                if let Some(hash) = conversation_hashes(key, self.own_worker.as_deref())
                    .into_iter()
                    .next()
                {
                    self.model.want(hash);
                }
                false
            }
        }
    }

    /// The transcript's lines from the bottom it shows, and whether it is at the end.
    fn at_bottom(&self) -> bool {
        let Some(topic) = self.model.open.as_deref() else {
            return false;
        };
        self.model
            .chats
            .get(topic)
            .is_none_or(|ui| ui.view.scroll == 0)
    }

    fn mark_read(&mut self) {
        if let Some(topic) = self.model.open.clone() {
            self.model.mark_read(&topic);
            self.flush();
        }
    }

    // MARK: Keys

    pub(crate) fn paste(&mut self, text: &str) {
        match self.focus {
            Focus::Composer => {
                if !self.paste_files(text) {
                    self.composer.paste(text);
                }
            }
            Focus::Search => {
                self.filter.query.push_str(&crate::dialog::one_line(text));
                self.rebuild();
            }
            Focus::List | Focus::Chat if self.model.open.is_some() => {
                self.focus = Focus::Composer;
                if !self.paste_files(text) {
                    self.composer.paste(text);
                }
            }
            _ => {}
        }
        if self.focus == Focus::Composer
            && let Some(topic) = self.composer_topic.clone()
        {
            self.remember_draft(&topic);
            self.drafts.save(false);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Outcome {
        let outcome = self.handle(key);
        self.deliver();
        self.flush();
        outcome
    }

    fn handle(&mut self, key: KeyEvent) -> Outcome {
        self.model.toast = None;
        if self.help {
            // Arrows and pages scroll the overlay; any other key closes it.
            let by: isize = match key.code {
                KeyCode::Down | KeyCode::Char('j') => 1,
                KeyCode::Up | KeyCode::Char('k') => -1,
                KeyCode::PageDown | KeyCode::Char(' ') => 10,
                KeyCode::PageUp => -10,
                KeyCode::Home => isize::MIN / 2,
                KeyCode::End => isize::MAX / 2,
                _ => {
                    self.help = false;
                    return Outcome::Stay;
                }
            };
            self.help_scroll = (self.help_scroll as isize).saturating_add(by).max(0) as usize;
            return Outcome::Stay;
        }
        if self.dialog.is_some() {
            self.dialog_key(key);
            return Outcome::Stay;
        }
        if self.chat_menu.is_some() {
            return self.chat_menu_key(key);
        }
        if self.reading_key(key) {
            return Outcome::Stay;
        }
        if matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            return match self.keys.action(key, false) {
                Some(ChatAction::CheatSheet) => {
                    self.help = true;
                    self.help_scroll = 0;
                    Outcome::Stay
                }
                Some(ChatAction::RetryHistory) => {
                    if let Start::Off(off) = &mut self.start
                        && off.again.is_none()
                    {
                        off.again = Some(planning(self.wake.clone()));
                    }
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        if self.focus == Focus::List {
            self.list_key_at = Some(std::time::Instant::now());
        }
        match self.focus {
            Focus::Search => return self.search_key(key),
            Focus::Composer => return self.composer_key(key),
            Focus::List | Focus::Chat => {}
        }
        let page = self.page.take();
        // After `g`, a plugin page's letter opens it on the Overview.
        if std::mem::take(&mut self.going) {
            if let KeyCode::Char(c) = key.code
                && key.modifiers.is_empty()
            {
                match self.nav_letters().into_iter().find(|n| n.letter == c) {
                    Some(nav) => {
                        return Outcome::Page {
                            plugin: nav.plugin,
                            page: nav.page,
                        };
                    }
                    None => self.model.toast = Some((format!("No plugin page has {c}."), true)),
                }
            }
            return Outcome::Stay;
        }
        // Rename and Delete are the terminal's own keys, outside the kit's.
        if key.modifiers.is_empty() {
            match key.code {
                KeyCode::F(2) => return self.rename(),
                KeyCode::Delete => return self.delete(),
                _ => {}
            }
        }
        match self.keys.action(key, false) {
            Some(ChatAction::Row(digit)) => {
                let digit = char::from(b'0' + digit);
                // In the open chat a digit presses the card's button.
                if page.is_none() && self.focus == Focus::Chat && self.pick_card(digit) {
                    return Outcome::Stay;
                }
                self.open_row(list::row_index(page, digit));
                Outcome::Stay
            }
            // A page letter waits for its digit.
            Some(ChatAction::ListPage(letter)) => {
                self.page = Some(letter);
                Outcome::Stay
            }
            Some(action) => self.act(action),
            None => {
                self.navigate(key);
                Outcome::Stay
            }
        }
    }

    /// What Usage & context's chat's agent can switch to, and its provider:
    /// none until its provider is read, or where it can't switch live.
    fn usage_choices(&self, topic: &str) -> Option<(usage::Choices, String)> {
        let provider = self
            .model
            .infos
            .get(topic)?
            .read
            .as_ref()?
            .0
            .provider
            .clone();
        let choices = usage::choices(&provider, self.model.topic(topic)?)?;
        Some((choices, provider))
    }

    /// Whether Chats runs against a real worker, whose choices it keeps.
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.start, Start::Live(_))
    }

    /// The plugins' pages by letter, as the worker gives them.
    pub(crate) fn nav_letters(&self) -> Vec<nav::NavLetter> {
        nav::letters(&self.model.contributions)
    }

    /// The chat Rename and Delete act on: in the list, its selected row;
    /// else the open chat.
    fn acted_on(&self) -> Option<String> {
        match self.focus {
            Focus::List => self.selected_topic().or_else(|| self.model.open.clone()),
            _ => self.model.open.clone().or_else(|| self.selected_topic()),
        }
    }

    fn rename(&mut self) -> Outcome {
        if let Some(topic) = self.acted_on() {
            let name = self
                .model
                .topic(&topic)
                .map(|t| t.title.clone())
                .unwrap_or_default();
            self.dialog = Some(Dialog::Rename { topic, name });
        }
        Outcome::Stay
    }

    fn delete(&mut self) -> Outcome {
        let mut topics: Vec<String> = self.picked.iter().cloned().collect();
        topics.sort();
        if topics.is_empty() {
            topics.extend(self.acted_on());
        }
        if !topics.is_empty() {
            self.dialog = Some(Dialog::Delete { topics });
        }
        Outcome::Stay
    }

    /// Whether keys go to text being typed: the message box or the search.
    /// Ctrl+C in the message box: empties it when it holds text, which the
    /// next Ctrl+C would quit with. False when there was none.
    pub(crate) fn clear_box(&mut self) -> bool {
        if self.focus != Focus::Composer || !self.composer.clear() {
            return false;
        }
        if let Some(topic) = self.composer_topic.clone() {
            self.remember_draft(&topic);
            self.drafts.save(true);
        }
        self.model.toast = Some((
            "Cleared · Ctrl+Z brings it back; Ctrl+C again quits".into(),
            false,
        ));
        true
    }

    pub(crate) fn typing(&self) -> bool {
        matches!(self.focus, Focus::Composer | Focus::Search)
    }

    /// Enter on the selected folded run, settled approval, or answered
    /// question opens or closes it; true when it was one.
    fn toggle_selected(&mut self) -> bool {
        let Some(topic) = self.model.open.clone() else {
            return false;
        };
        let Some(id) = self.model.ui(&topic).view.selected.clone() else {
            return false;
        };
        let foldable = id.starts_with("responses-")
            || self
                .model
                .chat
                .shown(Some(&topic), &id)
                .is_some_and(|message| {
                    let pending = self.drawn.as_ref().is_some_and(|d| {
                        d.transcript
                            .cards
                            .iter()
                            .any(|c| c.message == id && !c.choices.is_empty())
                    });
                    vendetta_kit::rows::is_resolved_question(&message)
                        || transcript::is_team_update(&message)
                        || message.answered.is_some()
                        || (message.approval.is_some() && !pending)
                });
        if !foldable {
            return false;
        }
        let unfolded = &mut self.model.ui(&topic).view.unfolded;
        if !unfolded.remove(&id) {
            unfolded.insert(id);
        }
        self.generation += 1;
        true
    }

    fn act(&mut self, action: ChatAction) -> Outcome {
        let open = self.model.open.clone();
        match action {
            ChatAction::SearchChats => self.focus = Focus::Search,
            ChatAction::NewAgent => return self.new_agent(),
            ChatAction::SelectAgents => {
                if let Some(topic) = self.selected_topic()
                    && !self.picked.remove(&topic)
                {
                    self.picked.insert(topic);
                }
            }
            ChatAction::MarkAllRead => self.model.mark_all_read(),
            ChatAction::MarkRead => {
                if let Some(topic) = open.or_else(|| self.selected_topic()) {
                    self.model.mark_read(&topic);
                }
            }
            ChatAction::Master | ChatAction::TalkToMaster => {
                let master = self
                    .model
                    .chat
                    .state
                    .topics
                    .values()
                    .filter(|t| t.master)
                    .max_by_key(|t| self.model.chat.activity(t))
                    .map(|t| t.id.clone());
                match master {
                    Some(master) => {
                        self.open_chat(&master);
                        if action == ChatAction::TalkToMaster {
                            self.focus = Focus::Composer;
                        }
                    }
                    None => self.model.toast = Some(("No Master chat yet.".into(), false)),
                }
            }
            ChatAction::Chats => {
                self.filter.project = None;
                self.focus = Focus::List;
                self.rebuild();
            }
            ChatAction::History => return Outcome::History,
            ChatAction::Tree | ChatAction::Projects => {
                self.filter.layout = if action == ChatAction::Tree {
                    list::Layout::Tree
                } else {
                    list::Layout::Projects
                };
                self.filter.project = None;
                self.rebuild();
            }
            ChatAction::NextChat | ChatAction::PreviousChat => {
                self.step_chat(action == ChatAction::NextChat);
            }
            ChatAction::NextWaiting | ChatAction::PreviousWaiting => {
                self.step_waiting(action == ChatAction::NextWaiting);
            }
            ChatAction::FocusComposer => {
                if self.focus == Focus::List {
                    self.open_selected();
                } else if open.is_some()
                    && !(self.focus == Focus::Chat
                        && (self.toggle_selected() || self.open_attachments()))
                {
                    self.focus = Focus::Composer;
                }
            }
            ChatAction::SendDraft => self.send(false),
            ChatAction::AttachFile => self.prompt_file(),
            ChatAction::PasteImage => self.paste_clipboard(),
            ChatAction::CloseChat => {
                if open.is_some() {
                    self.close_chat();
                } else if !self.filter.query.is_empty() || self.filter.project.is_some() {
                    self.filter.query.clear();
                    self.filter.project = None;
                    self.rebuild();
                }
            }
            ChatAction::Back => {
                // The chat open before, to flip between two, as the apps' Back.
                if let Some(previous) = self
                    .previous_chat
                    .clone()
                    .filter(|previous| self.model.topic(previous).is_some())
                {
                    self.open_chat(&previous);
                } else if self.focus == Focus::Chat {
                    self.focus = Focus::List;
                } else if self.filter.project.is_some() {
                    self.filter.project = None;
                    self.rebuild();
                }
            }
            ChatAction::CheatSheet => {
                self.help = true;
                self.help_scroll = 0;
            }
            ChatAction::Overview => return Outcome::Overview,
            ChatAction::Tasks => return Outcome::Tasks,
            ChatAction::Calendar => return Outcome::Calendar,
            ChatAction::Schedules => return Outcome::Schedules,
            ChatAction::Sharing => return Outcome::People,
            ChatAction::Settings => return Outcome::Settings,
            ChatAction::Reply => self.reply(),
            ChatAction::MessageActions => self.open_menu(),
            ChatAction::CopyMessage => self.copy_message(),
            ChatAction::FindInChat => self.start_find(),
            ChatAction::GoToPage => {
                self.going = true;
                self.model.toast = Some(("A plugin page's letter…".into(), false));
            }
            ChatAction::Stop => {
                if let Some(topic) = open {
                    self.stop(&topic);
                }
            }
            ChatAction::Queue => {
                let read_only = open
                    .as_deref()
                    .and_then(|topic| self.model.topic(topic))
                    .and_then(|topic| self.model.unreachable(topic));
                if let Some(note) = read_only {
                    self.model.toast = Some((note, true));
                } else if let Some(topic) = open {
                    self.dialog = Some(Dialog::Queue(queue::QueueDialog::new(&topic)));
                }
            }
            ChatAction::RetryHistory => {
                if let Some(topic) = self
                    .open()
                    .filter(|t| t.history == Some(TopicHistory::Failed))
                {
                    let topic = topic.id.clone();
                    self.model.retry_history(&topic);
                }
            }
            ChatAction::ToggleView => {
                return Outcome::Hide {
                    chat: self.open_hashes(),
                };
            }
            ChatAction::OpenPane => return self.terminal(),
            ChatAction::ChatActions => self.open_chat_menu(),
            ChatAction::Switcher => return Outcome::Switcher,
            ChatAction::SelectPrevious | ChatAction::SelectNext => {
                let by = if action == ChatAction::SelectNext {
                    1
                } else {
                    -1
                };
                match self.focus {
                    Focus::Chat => self.select_message(by),
                    _ => self.move_selection(by),
                }
            }
            ChatAction::ScrollUp
            | ChatAction::ScrollDown
            | ChatAction::HalfPageUp
            | ChatAction::HalfPageDown
            | ChatAction::LineUp
            | ChatAction::LineDown => {
                let page = self.height.max(1) as isize;
                let height = match action {
                    ChatAction::HalfPageUp | ChatAction::HalfPageDown => (page / 2).max(1),
                    ChatAction::LineUp | ChatAction::LineDown => 1,
                    _ => page,
                };
                let up = matches!(
                    action,
                    ChatAction::ScrollUp | ChatAction::HalfPageUp | ChatAction::LineUp
                );
                match self.focus {
                    Focus::Chat => self.scroll(if up { height } else { -height }),
                    _ => self.move_selection(if up { -height } else { height }),
                }
            }
            ChatAction::Top => match self.focus {
                Focus::Chat => self.scroll(isize::MAX / 2),
                _ => self.selected = 0,
            },
            ChatAction::Bottom => match self.focus {
                Focus::Chat => {
                    if let Some(topic) = self.model.open.clone() {
                        let view = &mut self.model.ui(&topic).view;
                        view.scroll = 0;
                        view.selected = None;
                        self.generation += 1;
                        self.mark_read();
                    }
                }
                _ => self.selected = self.rows.len().saturating_sub(1),
            },
            // Handled before an action is looked up.
            ChatAction::Row(_) | ChatAction::ListPage(_) => {}
        }
        Outcome::Stay
    }

    /// Keys no binding names: Right opens the selected row, Left leaves the chat.
    fn navigate(&mut self, key: KeyEvent) {
        match (self.focus, key.code) {
            (Focus::List, KeyCode::Right) => self.open_selected(),
            (Focus::Chat, KeyCode::Left) => self.focus = Focus::List,
            _ => {}
        }
    }

    fn move_selection(&mut self, by: isize) {
        self.selected = crate::select::step(self.selected, by, self.rows.len());
    }

    fn selected_topic(&self) -> Option<String> {
        self.rows.get(self.selected)?.topic().map(str::to_owned)
    }

    fn open_selected(&mut self) {
        match self.rows.get(self.selected).cloned() {
            Some(list::Row::Chat { topic, .. }) => self.open_chat(&topic),
            Some(list::Row::Section { title, .. })
                if self.filter.layout == list::Layout::Projects =>
            {
                self.filter.project = Some(title);
                self.selected = 0;
                self.rebuild();
            }
            _ => {}
        }
    }

    /// Opens the `index`th chat row, as its key says.
    fn open_row(&mut self, index: Option<usize>) {
        let Some(index) = index else {
            return;
        };
        let topic = self
            .rows
            .iter()
            .filter_map(list::Row::topic)
            .nth(index)
            .map(str::to_owned);
        if let Some(topic) = topic {
            self.open_chat(&topic);
        }
    }

    fn step_chat(&mut self, forward: bool) {
        let chats: Vec<&str> = self.rows.iter().filter_map(list::Row::topic).collect();
        if chats.is_empty() {
            return;
        }
        let at = self
            .model
            .open
            .as_deref()
            .or(self.rows.get(self.selected).and_then(list::Row::topic))
            .and_then(|topic| chats.iter().position(|t| *t == topic));
        let next = match (at, forward) {
            (None, _) => 0,
            (Some(at), true) => crate::select::down(at, chats.len()),
            (Some(at), false) => at.saturating_sub(1),
        };
        let topic = chats[next].to_owned();
        self.open_chat(&topic);
    }

    /// Tab: opens the next chat needing the owner (`waiting::next`), every
    /// chat of the layout counted whatever the search shows.
    /// Ctrl+R's label, as the owner bound it.
    fn retry_label(&self) -> String {
        self.keys
            .labels(ChatAction::RetryHistory)
            .first()
            .cloned()
            .unwrap_or_else(|| "Ctrl+R".into())
    }

    fn step_waiting(&mut self, forward: bool) {
        let all = list::Filter {
            layout: self.filter.layout,
            ..list::Filter::default()
        };
        let chats: Vec<waiting::Waiting> = list::rows(&self.model, &all)
            .iter()
            .filter_map(list::Row::topic)
            .filter_map(|id| self.model.topic(id))
            .map(|topic| waiting::Waiting {
                id: topic.id.clone(),
                state: self.model.state_of(topic).unwrap_or(AgentState::Unknown),
                unread: self.model.unread(&topic.id),
                muted: topic.muted,
            })
            .collect();
        // From the open chat, else from the top of the list.
        let current = self.model.open.clone();
        match waiting::next(&chats, current.as_deref(), forward) {
            Some(topic) => {
                let topic = topic.to_owned();
                if !self.filter.query.is_empty()
                    && !self
                        .rows
                        .iter()
                        .any(|row| row.topic() == Some(topic.as_str()))
                {
                    self.filter.query.clear();
                    self.rebuild();
                }
                self.open_chat(&topic);
            }
            None => self.model.toast = Some(("Nothing else needs you.".into(), false)),
        }
    }

    fn search_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                self.filter.query.clear();
                self.focus = Focus::List;
            }
            KeyCode::Enter => self.focus = Focus::List,
            KeyCode::Down => {
                self.focus = Focus::List;
                self.move_selection(1);
            }
            KeyCode::Backspace => {
                self.filter.query.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.filter.query.clear()
            }
            KeyCode::Char(c) if crate::keys::plain(&key) => self.filter.query.push(c),
            _ => return Outcome::Stay,
        }
        self.rebuild();
        // The first chat that matches is the one Enter opens.
        if let Some(first) = self.rows.iter().position(|row| row.topic().is_some()) {
            self.selected = first;
        }
        Outcome::Stay
    }

    fn composer_key(&mut self, key: KeyEvent) -> Outcome {
        // Chords the box does not read itself act as anywhere else.
        if let Some(action) = self.keys.action(key, true) {
            return self.act(action);
        }
        let action = self.composer.key(key, &self.keys);
        match action {
            ComposerAction::Send => self.send(false),
            ComposerAction::Queue => self.send(true),
            // Esc drops a reply first, as the apps' does; again, it leaves.
            ComposerAction::Leave if self.composer.reply_to.is_some() => self.cancel_reply(),
            ComposerAction::Leave => self.focus = Focus::Chat,
            ComposerAction::Editor => self.edit_wanted = true,
            ComposerAction::Stop => {
                if let Some(topic) = self.model.open.clone() {
                    self.stop(&topic);
                }
            }
            ComposerAction::RecallOlder | ComposerAction::RecallNewer => {
                if let Some(topic) = self.model.open.clone() {
                    let sent = self.sent(&topic);
                    let older = matches!(action, ComposerAction::RecallOlder);
                    self.composer.recall(&sent, older);
                }
            }
            ComposerAction::Changed => {
                if self.composer.text().contains('@') {
                    self.model.ask_tasks();
                    if let Some(topic) = self.model.open.clone() {
                        self.model.ask_people(&topic);
                    }
                }
                if let Some(topic) = self.composer_topic.clone() {
                    self.remember_draft(&topic);
                    self.drafts.save(false);
                }
            }
            ComposerAction::None | ComposerAction::Removed => {}
        }
        Outcome::Stay
    }

    /// What a message can name with @, as the apps offer it: a shared
    /// chat's other people, the message's photos, the Master, each chat by
    /// its project, then the tasks.
    fn mentionable(&self) -> Vec<composer::Mention> {
        let mut found: Vec<composer::Mention> = self
            .model
            .open
            .as_ref()
            .and_then(|topic| self.model.people.get(topic))
            .into_iter()
            .flatten()
            .map(|(name, shown)| composer::Mention {
                kind: "person",
                id: name.clone(),
                name: shown.clone(),
                details: Vec::new(),
            })
            .collect();
        found.extend(self.composer.photo_mentions());
        let mut project = String::new();
        for row in list::rows(&self.model, &list::Filter::default()) {
            match row {
                list::Row::Section { title, .. } => project = title,
                list::Row::Chat { topic, .. } => {
                    let Some(chat) = self.model.topic(&topic) else {
                        continue;
                    };
                    let (name, details) = if chat.master {
                        ("Master".to_owned(), Vec::new())
                    } else {
                        let project = chat
                            .group
                            .as_ref()
                            .and_then(|g| self.model.chat.state.groups.get(g))
                            .map_or_else(|| project.clone(), |g| g.name.clone());
                        (chat.title.clone(), vec![project])
                    };
                    if !name.trim().is_empty() {
                        found.push(composer::Mention {
                            kind: "agent",
                            id: chat.id.clone(),
                            name,
                            details,
                        });
                    }
                }
            }
        }
        for (id, title, project) in &self.model.tasks {
            found.push(composer::Mention {
                kind: "task",
                id: id.clone(),
                name: title.clone(),
                details: vec![project.clone()],
            });
        }
        found
    }

    /// The people of the open shared chat the message names, by name, making
    /// it a note; and what keeps it from going as one.
    fn note_people(&self) -> (Vec<String>, Option<&'static str>) {
        let people = self
            .model
            .open
            .as_ref()
            .and_then(|topic| self.model.people.get(topic));
        let Some(people) = people.filter(|p| !p.is_empty()) else {
            return (Vec::new(), None);
        };
        let shown: Vec<&str> = people.iter().map(|(_, shown)| shown.as_str()).collect();
        let named: Vec<String> = mentions::people_named(self.composer.text(), &shown)
            .into_iter()
            .map(|at| people[at].0.clone())
            .collect();
        if named.is_empty() {
            return (named, None);
        }
        let attached = !self.composer.attachments().is_empty();
        let reply = self.composer.reply_to.is_some();
        let held = match (attached, reply) {
            (true, true) => Some("Remove the attachments and the reply to send it as a note."),
            (true, false) => Some("Remove the attachments to send it as a note."),
            (false, true) => Some("Cancel the reply to send it as a note."),
            (false, false) => None,
        };
        (named, held)
    }

    /// What the owner sent to a chat, newest first, for Up to recall.
    fn sent(&self, topic: &str) -> Vec<String> {
        let mut sent: Vec<String> = Vec::new();
        for message in self.model.chat.list(topic).iter().rev() {
            let text = message.text.trim();
            if message.is_own() && !text.is_empty() && sent.last().is_none_or(|last| last != text) {
                sent.push(text.to_owned());
            }
        }
        sent
    }

    /// Sends the composer's text to the open chat, or queues it for after
    /// the agent's turn: while the chat's new agent still starts, a send is
    /// queued, as the apps put the composer in queue mode then.
    fn send(&mut self, queue: bool) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let text = self.composer.text().trim().to_owned();
        let attached = !self.composer.attachments().is_empty();
        if text.is_empty() && !attached {
            return;
        }
        if let Some(note) = self
            .model
            .topic(&topic)
            .and_then(|t| self.model.unreachable(t))
        {
            self.model.toast = Some((note, true));
            return;
        }
        // Naming a person of a shared chat makes it a note for its people,
        // never the agent: text alone, no reply, never queued.
        let (people, held) = self.note_people();
        if !people.is_empty() {
            if let Some(held) = held {
                self.model.toast = Some((held.into(), true));
            } else if !text.is_empty() && !self.model.noting(&topic) {
                self.model.note(&topic, &text, &people);
            }
            return;
        }
        let starting = self.model.topic(&topic).is_some_and(|t| t.start.is_some());
        let named = self.composer.references();
        if (queue || starting) && attached {
            self.model.toast = Some((
                "Attachments go with a send, not the queue: send it once the agent is ready."
                    .into(),
                false,
            ));
            return;
        }
        if queue || starting {
            self.model.queue_naming(&topic, &text, &named);
        } else {
            let reply = self.composer.reply_to.as_ref().map(|(id, _)| id.clone());
            let attachments = self.composer.attachments().to_vec();
            if self
                .model
                .send(&topic, &text, reply.as_deref(), &attachments, &named)
                .is_none()
            {
                return;
            }
            self.composer.take_attachments();
        }
        self.composer.set_text("");
        self.composer.reply_to = None;
        // A card answered in words: its next step takes the keys.
        if std::mem::take(&mut self.composer.answering) {
            self.focus = Focus::Chat;
        }
        self.forget_draft(&topic);
        self.drafts.save(true);
        let ui = self.model.ui(&topic);
        ui.draft.clear();
        ui.reply_to = None;
        ui.mentioned.clear();
        ui.view.scroll = 0;
        ui.view.selected = None;
        self.generation += 1;
    }

    /// Drops the reply the message box is set to, keeping its text.
    fn cancel_reply(&mut self) {
        self.composer.reply_to = None;
        self.composer.answering = false;
        if let Some(topic) = self.composer_topic.clone() {
            self.model.ui(&topic).reply_to = None;
            self.remember_draft(&topic);
            self.drafts.save(true);
        }
    }

    fn reply(&mut self) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let Some(id) = self.model.ui(&topic).view.selected.clone() else {
            self.model.toast = Some(("Select a message first (↑/↓).".into(), false));
            return;
        };
        let quote = self
            .model
            .chat
            .shown(Some(&topic), &id)
            .map(|m| m.text.lines().next().unwrap_or_default().to_owned())
            .unwrap_or_default();
        self.composer.reply_to = Some((id, quote));
        self.composer.answering = false;
        self.focus = Focus::Composer;
    }

    /// Ctrl+X: ends a running turn, as the apps' Stop button; else stops the
    /// agent after asking, or forces a stop that did not end it.
    fn stop(&mut self, topic: &str) {
        let Some(chat) = self.model.topic(topic) else {
            return;
        };
        if chat.shared.is_some() {
            self.model.toast = Some(("Stopping it stays with its sharer.".into(), true));
            return;
        }
        if let Some(note) = self.model.unreachable(chat) {
            self.model.toast = Some((note, true));
            return;
        }
        if chat.state == AgentState::Running && chat.stopping_ms.is_none() {
            // One interrupt at a time, as the apps' Stop waits for its answer.
            if !self.model.interrupting(topic) {
                self.model.interrupt(topic);
            }
        } else if chat.state != AgentState::Exited {
            self.dialog = Some(Dialog::Stop {
                topic: topic.to_owned(),
            });
        }
    }

    /// Picks a choice of the open chat's card by its number: the selected
    /// message's card, else the newest.
    fn pick_card(&mut self, digit: char) -> bool {
        let Some(index) = digit.to_digit(10).filter(|d| *d > 0) else {
            return false;
        };
        let Some(drawn) = &self.drawn else {
            return false;
        };
        let selected = self
            .model
            .open
            .as_deref()
            .and_then(|t| self.model.chats.get(t))
            .and_then(|ui| ui.view.selected.clone());
        let card = selected
            .and_then(|id| drawn.transcript.cards.iter().find(|c| c.message == id))
            .or_else(|| {
                drawn
                    .transcript
                    .cards
                    .iter()
                    .rev()
                    .find(|c| !c.choices.is_empty())
            });
        let Some(card) = card.cloned() else {
            return false;
        };
        let Some(choice) = card.choices.get(index as usize - 1) else {
            return false;
        };
        if choice.role.as_deref() == Some("reply") {
            // Other / custom and the note: the reply to the card is the answer.
            self.model
                .press(card.topic.as_deref(), &card.message, &choice.data);
            // Quoting the question, as the apps do.
            let question = self
                .model
                .chat
                .shown(card.topic.as_deref(), &card.message)
                .and_then(|m| {
                    // Its prompt is the step's heading, then the question.
                    let prompt = m.question.as_ref()?.prompt.clone();
                    prompt
                        .lines()
                        .rfind(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| choice.label.clone());
            self.composer.reply_to = Some((card.message.clone(), question));
            self.composer.answering = true;
            self.focus = Focus::Composer;
        } else {
            if choice.toggles
                && let Some(print) = self
                    .model
                    .chat
                    .shown(card.topic.as_deref(), &card.message)
                    .map(|message| transcript::card_print(&message))
                && let Some(topic) = self.model.open.clone()
            {
                // The router answers a toggle with a toast: the tick is kept here.
                let toggled = &mut self.model.ui(&topic).view.toggled;
                let entry = toggled
                    .entry(card.message.clone())
                    .or_insert_with(|| (print, HashSet::new()));
                if entry.0 != print {
                    *entry = (print, HashSet::new());
                }
                if !entry.1.remove(&choice.data) {
                    entry.1.insert(choice.data.clone());
                }
                self.generation += 1;
            }
            self.model
                .press(card.topic.as_deref(), &card.message, &choice.data);
        }
        true
    }

    fn select_message(&mut self, by: isize) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let Some(drawn) = &self.drawn else {
            return;
        };
        let ids: Vec<(String, std::ops::Range<usize>)> = drawn.transcript.spans.clone();
        let total = drawn.transcript.lines.len();
        if ids.is_empty() {
            return;
        }
        let height = self.height.max(1);
        let view = &mut self.model.ui(&topic).view;
        let bottom = total.saturating_sub(view.scroll);
        let top = bottom.saturating_sub(height);
        // The marker of what is below covers the last line while scrolled.
        let seen = bottom - usize::from(view.scroll > 0 && bottom > top);
        let shows = |range: &std::ops::Range<usize>| range.start < seen && range.end > top;
        let whole = |range: &std::ops::Range<usize>| range.start >= top && range.end <= seen;
        // A selection scrolled out of sight starts again from what shows.
        let at = view
            .selected
            .as_ref()
            .and_then(|id| ids.iter().position(|(i, _)| i == id))
            .filter(|&at| shows(&ids[at].1));
        let next = match at {
            // Up from the lowest message showing, Down from the highest.
            None if by < 0 => ids
                .iter()
                .rposition(|(_, range)| whole(range))
                .or_else(|| ids.iter().rposition(|(_, range)| shows(range)))
                .unwrap_or(ids.len() - 1),
            None if view.scroll == 0 => return,
            None => match ids
                .iter()
                .position(|(_, range)| whole(range))
                .or_else(|| ids.iter().position(|(_, range)| shows(range)))
            {
                Some(first) => first,
                None => return,
            },
            Some(at) => {
                let next = at as isize + by;
                if next >= ids.len() as isize {
                    view.selected = None;
                    view.scroll = 0;
                    return;
                }
                next.max(0) as usize
            }
        };
        view.selected = Some(ids[next].0.clone());
        // Keep the selected message on screen.
        let range = &ids[next].1;
        let bottom = total.saturating_sub(view.scroll);
        let top = bottom.saturating_sub(height);
        if range.start < top {
            view.scroll = total.saturating_sub(range.start + height);
        } else if range.end > bottom {
            view.scroll = total.saturating_sub(range.end);
        }
        self.generation += 1;
    }

    /// The mouse wheel: over the transcript it scrolls it, over the list it
    /// moves the list's selection, three lines a notch as the switcher's.
    pub(crate) fn mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        use crossterm::event::MouseEventKind;
        let by: isize = match mouse.kind {
            MouseEventKind::ScrollUp => 3,
            MouseEventKind::ScrollDown => -3,
            _ => return,
        };
        let at = ratatui::layout::Position::new(mouse.column, mouse.row);
        if self.transcript_area.contains(at) && self.model.open.is_some() {
            self.scroll(by);
        } else if self.list_area.contains(at) {
            self.move_selection(-by);
        }
    }

    /// Scrolls the open chat by `by` lines, up when positive. Past the top it
    /// shows more of the messages held, then asks Vendetta for older ones.
    fn scroll(&mut self, by: isize) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let (total, earlier) = self
            .drawn
            .as_ref()
            .map_or((0, false), |d| (d.transcript.lines.len(), d.earlier));
        let height = self.height.max(1);
        let top = total.saturating_sub(height);
        let ui = self.model.ui(&topic);
        let wanted = (ui.view.scroll as isize + by).max(0) as usize;
        ui.view.scroll = wanted.min(top);
        if wanted > top || ui.view.scroll == top && by > 0 {
            if earlier {
                ui.window += model::WINDOW;
                self.generation += 1;
            } else {
                self.model.load_older(&topic);
            }
        }
        if self.at_bottom() {
            self.mark_read();
        }
    }

    fn new_agent(&mut self) -> Outcome {
        let topic = self
            .model
            .open
            .clone()
            .or_else(|| self.selected_topic())
            .and_then(|t| self.model.topic(&t).cloned());
        let section = self
            .rows
            .get(..=self.selected)
            .unwrap_or(&self.rows)
            .iter()
            .rev()
            .find_map(|row| match row {
                list::Row::Section { title, .. } => Some(title.clone()),
                list::Row::Chat { .. } => None,
            });
        let project = topic
            .as_ref()
            .and_then(|t| t.group.as_ref())
            .and_then(|g| self.model.chat.state.groups.get(g))
            .map(|g| g.name.clone())
            .or(section)
            .unwrap_or_default();
        let cwd = topic
            .and_then(|t| t.checkout)
            .map(|c| c.path)
            .unwrap_or_default();
        Outcome::NewAgent { project, cwd }
    }

    fn dialog_key(&mut self, key: KeyEvent) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if let Dialog::Queue(queue) = dialog {
            if !queue.key(key, &mut self.model) {
                self.dialog = None;
            }
            return;
        }
        if let Dialog::Usage(view) = dialog {
            let topic = view.topic.clone();
            let mut view = view.clone();
            let choices = self.usage_choices(&topic);
            let asked = view.key(key, choices.as_ref().map(|(c, _)| c));
            self.dialog = Some(Dialog::Usage(view));
            match asked {
                usage::Asked::Stay => {}
                usage::Asked::Close => self.dialog = None,
                usage::Asked::Refresh => self.model.read_info(&topic),
                usage::Asked::Choose { model, effort } => {
                    if let Some((_, provider)) = choices {
                        self.model.set_choice(&topic, &provider, &model, &effort);
                    }
                }
            }
            return;
        }
        let confirm = key.code == KeyCode::Enter;
        if key.code == KeyCode::Esc {
            self.dialog = None;
            return;
        }
        if matches!(dialog, Dialog::Attach { .. }) {
            self.prompt_key(key);
            return;
        }
        match dialog {
            Dialog::Rename { topic, name } => match key.code {
                KeyCode::Enter => {
                    let (topic, name) = (topic.clone(), name.clone());
                    self.dialog = None;
                    self.model.rename(&topic, &name);
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => name.clear(),
                KeyCode::Char(c) if crate::keys::plain(&key) => name.push(c),
                _ => {}
            },
            Dialog::Picture { topic, input } => match key.code {
                KeyCode::Enter => {
                    let (topic, input) = (topic.clone(), input.clone());
                    match chat_actions::picture_args(&topic, &input) {
                        Ok(args) => {
                            self.dialog = None;
                            let done = if input.trim().is_empty() {
                                "Picture removed"
                            } else {
                                "Picture changed"
                            };
                            self.model.agent_action(&topic, "avatar", args, done);
                        }
                        Err(error) => self.model.toast = Some((error, true)),
                    }
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.clear()
                }
                KeyCode::Char(c) if crate::keys::plain(&key) => input.push(c),
                _ => {}
            },
            Dialog::Managers(managers) => {
                if let Some(save) = managers.key(key, &self.model) {
                    self.dialog = None;
                    let (topic, picked, done) = save;
                    self.model.agent_action(
                        &topic,
                        "managers",
                        serde_json::json!({"topic": topic, "managers": picked}),
                        &done,
                    );
                }
            }
            Dialog::Delete { topics } if confirm || key.code == KeyCode::Char('y') => {
                let topics = std::mem::take(topics);
                self.dialog = None;
                for topic in &topics {
                    self.model.delete(topic);
                    self.picked.remove(topic);
                }
            }
            Dialog::Stop { topic } if confirm || key.code == KeyCode::Char('y') => {
                let topic = topic.clone();
                self.dialog = None;
                self.model.stop(&topic);
            }
            Dialog::Confirm { .. } if confirm || key.code == KeyCode::Char('y') => {
                if let Some(Dialog::Confirm {
                    topic,
                    action,
                    args,
                    done,
                    ..
                }) = self.dialog.take()
                {
                    self.model.agent_action(&topic, action, args, &done);
                }
            }
            _ => {}
        }
    }

    /// A plugin page an action's result asked to show, once.
    pub(crate) fn take_follow(&mut self) -> Option<(String, String)> {
        self.model.follow.take()
    }

    /// The open chat's terminal pane, for Ctrl+O.
    pub(crate) fn terminal(&self) -> Outcome {
        let Some(topic) = self.open() else {
            return Outcome::Stay;
        };
        Outcome::Terminal {
            conversation: topic.conversation.clone(),
            fleet_key: topic.fleet_key.clone(),
            worker: topic.worker.as_ref().map(|w| w.name.clone()),
        }
    }

    /// Tests: a view of `frames`, sending nothing.
    #[cfg(test)]
    pub(crate) fn detached(frames: &[serde_json::Value]) -> Self {
        let mut model = Model::new(None);
        model.apply(session::Incoming::Link(Link::Online));
        for frame in frames {
            model.apply(session::Incoming::Frame(frame.clone()));
        }
        model.outbox.clear();
        let mut view = Self::with(
            Start::Detached,
            model,
            &crate::config::Config::default(),
            None,
        );
        view.rebuild();
        view
    }

    /// Tests: what the view asked to send.
    #[cfg(test)]
    pub(crate) fn outbox(&self) -> &[serde_json::Value] {
        &self.model.outbox
    }

    // MARK: The switcher's preview

    /// Shows no chat, for the preview while its agent's chat is not listed yet.
    pub(crate) fn close_open(&mut self) {
        if self.model.open.is_some() {
            self.close_chat();
        }
    }

    /// The message box of the open chat takes the keys.
    pub(crate) fn write(&mut self) {
        if self.model.open.is_some() {
            self.focus = Focus::Composer;
        }
    }

    /// Keys from the preview: the open chat's, never the list's.
    pub(crate) fn panel_key(&mut self, key: KeyEvent) -> Outcome {
        if matches!(self.focus, Focus::List | Focus::Search) {
            self.focus = Focus::Chat;
        }
        match self.keys.action(key, self.focus == Focus::Composer) {
            // Closing it, or going back, returns to the agents.
            Some(ChatAction::CloseChat | ChatAction::Back) => Outcome::Hide { chat: Vec::new() },
            // The list's keys have no list here: the Chats view takes them.
            Some(
                ChatAction::Chats
                | ChatAction::SearchChats
                | ChatAction::NextChat
                | ChatAction::PreviousChat
                | ChatAction::NextWaiting
                | ChatAction::PreviousWaiting
                | ChatAction::ListPage(_)
                | ChatAction::Master
                | ChatAction::TalkToMaster,
            ) => Outcome::ToChats(key),
            // A digit presses the open card's button, never opens a row.
            Some(ChatAction::Row(digit)) if self.focus == Focus::Chat => {
                self.pick_card(char::from(b'0' + digit));
                self.flush();
                Outcome::Stay
            }
            _ => self.key(key),
        }
    }

    /// Scrolls the open chat from the preview, up when `by` is positive;
    /// zero goes to the newest message.
    pub(crate) fn scroll_panel(&mut self, by: isize) {
        if by == 0 {
            if let Some(topic) = self.model.open.clone() {
                self.model.ui(&topic).view.scroll = 0;
                self.mark_read();
            }
        } else {
            self.scroll(by);
        }
        self.flush();
    }

    /// The open chat alone, its transcript and message box, in the preview.
    /// The open chat in the preview's place; `hints` its keys while idle
    /// and while written in.
    pub(crate) fn draw_panel(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        hints: (String, String),
    ) {
        self.panel_hint = Some(hints);
        self.list_area = Rect::default();
        self.transcript_area = Rect::default();
        let words = match &self.start {
            Start::Planning(_) => Some("Connecting to the app plugin…".to_owned()),
            Start::Off(off) => Some(off.words(&self.retry_label())),
            _ if self.open().is_none() => {
                Some("Its chat shows as soon as the app lists it.".to_owned())
            }
            _ => None,
        };
        match words {
            Some(words) => frame.render_widget(
                Paragraph::new(words)
                    .style(Style::default().fg(MUTED))
                    .wrap(Wrap { trim: true }),
                area,
            ),
            None => self.draw_chat(frame, area, icons, now_ms()),
        }
        self.draw_reader(frame, area);
    }

    // MARK: Drawing

    /// Clears a toast shown longer than it stays.
    fn expire_toast(&mut self, now: std::time::Instant) {
        let Some(toast) = &self.model.toast else {
            self.toast_shown = None;
            return;
        };
        match &self.toast_shown {
            Some((shown, since)) if shown == toast => {
                let stays = if toast.1 { WARNING } else { TOAST };
                if now.duration_since(*since) >= stays {
                    self.model.toast = None;
                    self.toast_shown = None;
                }
            }
            _ => self.toast_shown = Some((toast.clone(), now)),
        }
    }

    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        compact: bool,
        status: Option<(&str, bool)>,
    ) {
        let now = now_ms();
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.top_line()), top);
        if matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            let words = match &self.start {
                Start::Off(off) => off.words(&self.retry_label()),
                _ => "Connecting to the app plugin…".into(),
            };
            frame.render_widget(
                Paragraph::new(words)
                    .style(Style::default().fg(FG))
                    .wrap(Wrap { trim: true }),
                body.inner(Margin::new(2, 1)),
            );
        } else {
            let open = self.model.open.is_some();
            let (list_area, chat_area) = if compact {
                if open && self.focus != Focus::List && self.focus != Focus::Search {
                    (None, Some(body))
                } else {
                    (Some(body), None)
                }
            } else {
                let [left, right] =
                    Layout::horizontal([Constraint::Percentage(36), Constraint::Min(20)])
                        .areas(body);
                (Some(left), Some(right))
            };
            self.list_area = list_area.unwrap_or_default();
            self.transcript_area = Rect::default();
            if let Some(area) = list_area {
                list::draw(
                    frame,
                    area,
                    &self.model,
                    &self.rows,
                    list::Cursor {
                        selected: self.selected,
                        page: self.page,
                        picked: &self.picked,
                        focused: self.focus == Focus::List,
                    },
                    icons,
                    now,
                );
            }
            if let Some(area) = chat_area {
                if open {
                    self.draw_chat(frame, area, icons, now);
                } else {
                    self.draw_no_chat(frame, area);
                }
            }
        }
        self.expire_toast(std::time::Instant::now());
        let status = status
            .map(|(text, warn)| (text.to_owned(), warn))
            .or_else(|| self.model.toast.clone());
        let line = match status {
            Some((text, warning)) => {
                Line::styled(text, Style::default().fg(if warning { RED } else { FG }))
            }
            None => Line::styled(
                fit_hints(&self.hints(), bottom.width.into()),
                Style::default().fg(MUTED),
            ),
        };
        frame.render_widget(Paragraph::new(line), bottom);
        if let Some(dialog) = &self.dialog {
            self.draw_dialog(frame, dialog);
        }
        if self.help {
            let pages = nav::help_rows(
                &self.nav_letters(),
                &self.keys.label(ChatAction::GoToPage).unwrap_or_default(),
            );
            help::draw_help(frame, area, &self.keys, &pages, &mut self.help_scroll);
        }
        self.draw_reader(frame, area);
    }

    fn top_line(&self) -> Line<'static> {
        let mut spans = vec![Span::styled(
            "Chats",
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        )];
        let link = match (&self.start, &self.model.link) {
            (Start::Live(_), Link::Online) => self
                .model
                .direct()
                .map(|w| (format!("Direct to {}", w.name), YELLOW)),
            (Start::Live(_), Link::Connecting) => Some(("Connecting…".into(), YELLOW)),
            (Start::Live(_), Link::Waiting(seconds)) => Some((
                format!("Offline · trying again in {}s", seconds.ceil() as u64),
                YELLOW,
            )),
            (Start::Live(_), Link::Refused { message, .. }) => Some((message.clone(), RED)),
            _ => None,
        };
        if let Some((text, color)) = link {
            spans.push(Span::styled(
                format!("  {text}"),
                Style::default().fg(color),
            ));
        }
        if !matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            let (need, unread) = self.waiting_counts();
            if need > 0 {
                spans.push(Span::styled(
                    format!("  {need} need you"),
                    Style::default().fg(YELLOW),
                ));
            }
            if unread > 0 {
                spans.push(Span::styled(
                    format!("  {unread} unread"),
                    Style::default().fg(crate::dialog::MAUVE),
                ));
            }
        }
        if self.focus == Focus::Search || !self.filter.query.is_empty() {
            spans.push(Span::styled(
                format!("  /{}", self.filter.query),
                Style::default().fg(FG),
            ));
            if self.focus == Focus::Search {
                spans.push(Span::styled("▏", Style::default().fg(FG)));
            }
        }
        if let Some(project) = &self.filter.project {
            spans.push(Span::styled(
                format!("  {project}"),
                Style::default().fg(MUTED),
            ));
        }
        Line::from(spans)
    }

    /// Counts of what waits beside the title: chats needing the owner, and
    /// unread replies in the others.
    fn waiting_counts(&self) -> (usize, usize) {
        let (mut need, mut unread) = (0, 0);
        for topic in self.model.chat.state.topics.values() {
            if self
                .model
                .state_of(topic)
                .is_some_and(AgentState::needs_attention)
            {
                need += 1;
            } else if !topic.muted {
                unread += self.model.unread(&topic.id);
            }
        }
        (need, unread)
    }

    /// Whether the terminal's cursor shows: only in the message box being
    /// written in, never over its idle hint.
    fn shows_cursor(&self) -> bool {
        self.focus == Focus::Composer
    }

    /// The open chat's footer, with the owner's keys, most needed first.
    fn chat_hints(&self) -> String {
        use ChatAction as A;
        let keys = &self.keys;
        let mut hints: Vec<String> = Vec::new();
        let mut add = |key: Option<String>, what: &str| {
            if let Some(key) = key {
                hints.push(format!("{key} {what}"));
            }
        };
        add(keys.label(A::FocusComposer), "message");
        add(keys.label(A::CloseChat), "close");
        add(keys.label(A::NextWaiting), "needs you");
        add(keys.pair(A::SelectPrevious, A::SelectNext), "select");
        add(keys.pair(A::ScrollUp, A::ScrollDown), "scroll");
        add(keys.pair(A::HalfPageUp, A::HalfPageDown), "half page");
        add(keys.label(A::MessageActions), "actions");
        add(keys.label(A::FindInChat), "find");
        add(keys.label(A::Reply), "reply");
        add(Some("1–9".to_owned()), "pick");
        add(keys.label(A::OpenPane), "terminal");
        add(keys.label(A::CheatSheet), "keys");
        hints.join(" · ")
    }

    /// The footer's keys, most needed first; the last, `?`, always shows.
    fn hints(&self) -> String {
        match self.focus {
            Focus::Composer if self.composer.mention_open() => {
                "Tab or Enter name it · ↑↓ pick · Esc close the menu".into()
            }
            Focus::Composer if self.composer.menu_open() => {
                "Tab complete · ↑↓ pick · Enter send as typed · Esc close the menu".into()
            }
            Focus::Composer => {
                "Enter send · Alt+Enter new line · Ctrl+Enter/Alt+Q queue · Esc leave".into()
            }
            Focus::Search => "Type to filter · Enter keep · Esc clear".into(),
            Focus::Chat => self.chat_hints(),
            Focus::List => "1–9 open · Tab needs you · / search · n new · Ctrl+G agents · Ctrl+O terminal · ? keys".into(),
        }
    }

    /// Beside the list with no chat open: how to open one.
    fn draw_no_chat(&self, frame: &mut Frame, area: Rect) {
        // The shortest of each action's keys: Tab, not Alt+Shift+↓.
        let label = |action| {
            self.keys
                .labels(action)
                .into_iter()
                .min_by_key(String::len)
                .unwrap_or_default()
        };
        let lines = vec![
            Line::styled(
                "No chat open",
                Style::default().fg(FG).add_modifier(Modifier::BOLD),
            ),
            Line::default(),
            Line::styled(
                format!(
                    "1–9 opens a chat · {} the next needing you · {} a new agent",
                    label(ChatAction::NextWaiting),
                    label(ChatAction::NewAgent),
                ),
                Style::default().fg(MUTED),
            ),
        ];
        let top = area.height.saturating_sub(lines.len() as u16) / 3;
        frame.render_widget(
            Paragraph::new(lines)
                .alignment(ratatui::layout::Alignment::Center)
                .wrap(Wrap { trim: true }),
            Rect {
                y: area.y + top,
                height: area.height - top,
                ..area
            },
        );
    }

    /// An open chat with nothing to show yet, as the apps say it.
    fn empty_note(&self, topic: &Topic) -> Option<(String, String)> {
        if topic.start.is_some() || topic.history.is_some() {
            return None;
        }
        if let Some(note) = self.model.unreachable(topic) {
            // On a worker it pairs with, another's chat is read-only, not down.
            if self.model.direct().is_none()
                && self
                    .model
                    .endpoints
                    .as_ref()
                    .is_some_and(|e| e.paired_worker().is_some())
            {
                return Some(("No messages yet".into(), note));
            }
            let name = topic
                .worker
                .as_ref()
                .map_or("Its worker", |w| w.name.as_str());
            let why = if self.model.direct().is_some() {
                "Its messages show once the coordinator is back."
            } else {
                "Its messages show once it links again."
            };
            return Some((format!("{name} can't be reached"), why.into()));
        }
        Some(("No messages yet".into(), "Send a prompt to start.".into()))
    }

    fn draw_chat(&mut self, frame: &mut Frame, area: Rect, icons: &IconSet, now: i64) {
        let Some(topic) = self.open().cloned() else {
            return;
        };
        let unreachable = self.model.unreachable(&topic);
        let queue = self.queue_lines(&topic.id);
        let composer_height = if unreachable.is_some() {
            2
        } else {
            self.composer.height(area.width, area.height, &self.images)
                + u16::from(!self.note_people().0.is_empty())
        };
        // The title row, then a blank line before the transcript.
        let [header, body, queued, composer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(queue.len() as u16),
            Constraint::Length(composer_height),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.header(&topic, icons, now)), header);
        self.draw_transcript(frame, body, &topic, now);
        self.draw_find_and_menu(frame, body);
        if !queue.is_empty() {
            frame.render_widget(Paragraph::new(queue), queued);
        }
        match unreachable {
            Some(note) => frame.render_widget(
                Paragraph::new(note)
                    .style(Style::default().fg(MUTED))
                    .wrap(Wrap { trim: true }),
                composer,
            ),
            None => {
                let mut area = composer;
                let (people, held) = self.note_people();
                if !people.is_empty() {
                    let words = match held {
                        Some(held) => format!("{} {held}", mentions::NOTE_WARNING),
                        None => mentions::NOTE_WARNING.to_owned(),
                    };
                    frame.render_widget(
                        Paragraph::new(Line::styled(
                            crate::dialog::one_line(&words),
                            Style::default().fg(crate::dialog::YELLOW),
                        )),
                        Rect { height: 1, ..area },
                    );
                    area.y += 1;
                    area.height = area.height.saturating_sub(1);
                }
                let empty: Vec<(String, String)> = Vec::new();
                let commands = self.model.commands.get(&topic.id).unwrap_or(&empty);
                let loading = self.model.commands_loading(&topic.id);
                let mentionable = self.mentionable();
                let cursor =
                    self.composer
                        .draw(frame, area, commands, loading, &mentionable, &self.images);
                // The terminal's cursor only in a box that takes the keys.
                if let Some(at) = cursor.filter(|_| self.shows_cursor()) {
                    frame.set_cursor_position(at);
                }
                if self.focus == Focus::Composer
                    && let Some((_, typing)) = &self.panel_hint
                {
                    let words = format!(" {typing} ");
                    let width = (words.chars().count() as u16).min(area.width);
                    let rule = Rect {
                        x: area.x + area.width - width,
                        width,
                        height: 1,
                        ..area
                    };
                    frame.render_widget(
                        Paragraph::new(Line::styled(words, Style::default().fg(MUTED))),
                        rule,
                    );
                }
                if self.focus != Focus::Composer && self.composer.text().is_empty() {
                    let line = Rect {
                        y: area.y + area.height.saturating_sub(1),
                        height: 1,
                        ..area
                    };
                    // Over the composer's own hint, which is longer.
                    frame.render_widget(Clear, line);
                    let hint = self
                        .panel_hint
                        .as_ref()
                        .map(|(idle, _)| idle.clone())
                        .unwrap_or_else(|| "Enter to write a message".to_owned());
                    frame.render_widget(
                        Paragraph::new(Line::styled(hint, Style::default().fg(MUTED))),
                        line,
                    );
                }
            }
        }
    }

    /// The chat's queue above the message box, three rows at most: a
    /// stopped queue first, then what waits, then how many more and what a
    /// restart dropped, with the key that opens it.
    fn queue_lines(&self, topic: &str) -> Vec<Line<'static>> {
        let state = &self.model.chat.state;
        let items: Vec<String> = state
            .queues
            .get(topic)
            .map(|q| q.items.iter().map(|i| queue::shown(&i.text)).collect())
            .unwrap_or_default();
        let paused = state.queues.get(topic).is_some_and(|q| q.paused);
        let dropped = state.dropped.get(topic).map_or(0, Vec::len);
        let mut lines = Vec::new();
        if paused {
            lines.push(Line::styled(
                "Queue stopped: a queued message was refused · Q to resume",
                Style::default().fg(YELLOW),
            ));
        }
        let mut notes = Vec::new();
        let room = 3 - lines.len() - usize::from(dropped > 0 || items.len() > 3 - lines.len());
        for text in items.iter().take(room) {
            lines.push(Line::styled(
                format!("Queued · {}", crate::dialog::one_line(text)),
                Style::default().fg(MUTED),
            ));
        }
        if items.len() > room {
            notes.push(format!("+{} more queued", items.len() - room));
        }
        if dropped > 0 {
            notes.push(format!("{dropped} lost in a restart"));
        }
        if !notes.is_empty() {
            lines.push(Line::styled(
                format!("{} · Q opens the queue", notes.join(" · ")),
                Style::default().fg(if dropped > 0 { YELLOW } else { MUTED }),
            ));
        }
        lines
    }

    fn header(&self, topic: &Topic, icons: &IconSet, now: i64) -> Line<'static> {
        let state = list::shown(self.model.state_of(topic));
        let glyph = state.map_or(icons.get(Icon::Exited), |s| s.icon(icons));
        let mut spans = vec![
            Span::styled(
                format!("{glyph} "),
                Style::default().fg(crate::plugin_page::state_color(state)),
            ),
            Span::styled(
                topic.title.clone(),
                Style::default().fg(FG).add_modifier(Modifier::BOLD),
            ),
        ];
        let unreachable = self.model.unreachable(topic).is_some();
        let interrupting = self.model.interrupting(&topic.id);
        let doing = match list::doing(topic, unreachable, now) {
            // Until Vendetta answers the interrupt, as the apps' Stop reads.
            Some(_) if interrupting && topic.state == AgentState::Running => "Stopping…".into(),
            doing => doing.unwrap_or_else(|| topic.state.label().to_owned()),
        };
        spans.push(Span::styled(
            format!("  {doing}"),
            Style::default().fg(MUTED),
        ));
        // Where it runs: its project, then its worker.
        let project = topic
            .group
            .as_ref()
            .and_then(|id| self.model.chat.state.groups.get(id))
            .map(|group| group.name.as_str());
        // The worker by its icon and name; a tag standing in for the icon is its name.
        let worker = topic.worker.as_ref().map(|w| {
            match self
                .model
                .worker_icon(topic)
                .as_deref()
                .and_then(|i| icons.worker(i))
            {
                Some(glyph) => format!("{glyph} {}", w.name),
                None => w.name.clone(),
            }
        });
        let place: Vec<&str> = [project, worker.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        if !place.is_empty() {
            spans.push(Span::styled(
                format!("  {}", place.join(" · ")),
                Style::default().fg(MUTED),
            ));
        }
        if let Some(shared) = &topic.shared {
            spans.push(Span::styled(
                format!("  Shared by {}", shared.by),
                Style::default().fg(MUTED),
            ));
        }
        if topic.state == AgentState::Running
            && !unreachable
            && topic.shared.is_none()
            && !interrupting
        {
            spans.push(Span::styled("  Ctrl+X stop", Style::default().fg(MUTED)));
        }
        Line::from(spans)
    }

    fn draw_transcript(&mut self, frame: &mut Frame, area: Rect, topic: &Topic, now: i64) {
        self.height = area.height as usize;
        self.transcript_area = area;
        let fresh = self.drawn.as_ref().is_some_and(|d| {
            d.topic == topic.id
                && d.width == area.width
                && d.generation == self.generation
                && d.transcript.changes_at.is_none_or(|at| now < at)
        });
        if !fresh {
            let window = self.model.ui(&topic.id).window;
            let finding = self.find.is_some();
            let options = vendetta_kit::rows::RowsOptions {
                // Finding shows every message held, none folded, as the apps.
                rows: if finding { usize::MAX } else { window },
                show_thinking: false,
                show_tool_calls: true,
                fold_responses: !finding,
                running: topic.state == AgentState::Running,
            };
            let messages = self.model.chat.list(&topic.id);
            let earlier = vendetta_kit::rows::window_start(messages, &options) > 0;
            let mut view = self
                .model
                .chats
                .get(&topic.id)
                .map(|ui| ui.view.clone())
                .unwrap_or_default();
            view.shared = topic
                .shared
                .as_ref()
                .map(|s| s.state == vendetta_app_wire::PeerState::Linked);
            view.read_only = self.model.unreachable(topic).is_some();
            view.turn_started_ms = topic.turn_started_ms;
            view.seen_running_ms = (topic.state == AgentState::Running)
                .then(|| *self.running_seen.entry(topic.id.clone()).or_insert(now));
            if topic.state != AgentState::Running {
                self.running_seen.remove(&topic.id);
            }
            view.agent = Some(topic.title.clone());
            view.cap = self.chat_width;
            view.graphics = self.images.enabled();
            view.images = self.images.blobs();
            let built = transcript::transcript(messages, &view, area.width, now, &options);
            let wanted = built.wanted.clone();
            self.drawn = Some(Drawn {
                topic: topic.id.clone(),
                width: area.width,
                generation: self.generation,
                transcript: built,
                earlier,
            });
            self.want_previews(wanted);
        }
        if self.reveal.is_some() {
            self.reveal_drawn(&topic.id);
            // Built again with the match selected.
            return self.draw_transcript(frame, area, topic, now);
        }
        let Some(drawn) = &self.drawn else {
            return;
        };
        let lines = &drawn.transcript.lines;
        let scroll = self
            .model
            .chats
            .get(&topic.id)
            .map_or(0, |ui| ui.view.scroll);
        let height = area.height as usize;
        let end = lines.len().saturating_sub(scroll);
        let start = end.saturating_sub(height);
        if lines.is_empty()
            && !self.model.chat.has_older(Some(&topic.id))
            && let Some((title, words)) = self.empty_note(topic)
        {
            let top = area.height.saturating_sub(2) / 3;
            frame.render_widget(
                Paragraph::new(vec![
                    Line::styled(title, Style::default().fg(FG).add_modifier(Modifier::BOLD)),
                    Line::styled(words, Style::default().fg(MUTED)),
                ])
                .alignment(ratatui::layout::Alignment::Center),
                Rect {
                    y: area.y + top,
                    height: area.height - top,
                    ..area
                },
            );
            return;
        }
        let mut shown: Vec<Line> = lines[start..end].to_vec();
        // Which transcript line each shown one is: none for a note.
        let mut origin: Vec<Option<usize>> = (start..end).map(Some).collect();
        let mut note_above = |shown: &mut Vec<Line>, line: Line<'static>| {
            if shown.len() >= height && !shown.is_empty() {
                shown.remove(0);
                origin.remove(0);
            }
            shown.insert(0, line);
            origin.insert(0, None);
        };
        if start == 0 && (drawn.earlier || self.model.chat.has_older(Some(&topic.id))) {
            let loading = self.model.chat.loading_older(Some(&topic.id));
            let note = if loading {
                "Loading earlier messages…"
            } else {
                "PgUp for earlier messages"
            };
            note_above(&mut shown, Line::styled(note, Style::default().fg(MUTED)));
        }
        if let Some(note) = self.history_note(topic) {
            note_above(&mut shown, note);
        }
        frame.render_widget(Paragraph::new(shown), area);
        hyperlinks(frame.buffer_mut(), area, &origin, &drawn.transcript.links);
        if scroll > 0 {
            let below = Rect {
                y: area.y + area.height.saturating_sub(1),
                height: 1,
                ..area
            };
            frame.render_widget(Clear, below);
            // What arrived since it was last read, as the apps' jump badge.
            let what = match self.model.chat.unread(Some(&topic.id)) {
                0 => "↓ Newest".to_owned(),
                1 => "↓ 1 new".to_owned(),
                count => format!("↓ {count} new"),
            };
            let words = match self.keys.label(ChatAction::Bottom) {
                Some(key) => format!("{what} · {key}"),
                None => what,
            };
            frame.render_widget(
                Paragraph::new(Line::styled(words, Style::default().fg(YELLOW)))
                    .alignment(Alignment::Right),
                below,
            );
        }
    }

    /// Above the transcript while the chat's history could not be read, or
    /// is being read again: never an empty chat.
    fn history_note(&self, topic: &Topic) -> Option<Line<'static>> {
        match topic.history? {
            TopicHistory::Failed => {
                let mut spans = vec![Span::styled(
                    "Couldn't load this chat's history",
                    Style::default().fg(YELLOW),
                )];
                if let Some(key) = self.keys.label(ChatAction::RetryHistory) {
                    spans.push(Span::styled(
                        format!("  {key} Retry"),
                        Style::default().fg(MUTED),
                    ));
                }
                Some(Line::from(spans))
            }
            TopicHistory::Retrying => {
                Some(Line::styled("Loading history…", Style::default().fg(MUTED)))
            }
        }
    }

    fn draw_dialog(&self, frame: &mut Frame, dialog: &Dialog) {
        let (title, body, danger) = match dialog {
            Dialog::Queue(queue) => return queue.draw(frame, &self.model),
            Dialog::Attach { input, matches } => {
                let mut body = format!("{input}▏\n");
                for name in matches.iter().take(attaching::PROMPT_ROWS) {
                    body.push_str(&format!("  {name}\n"));
                }
                if matches.len() > attaching::PROMPT_ROWS {
                    body.push_str(&format!(
                        "  +{} more\n",
                        matches.len() - attaching::PROMPT_ROWS
                    ));
                }
                body.push_str("\nTab complete · Enter attach · Esc cancel");
                let inner = crate::dialog::modal(frame, "Attach a file", 72, 14);
                frame.render_widget(
                    Paragraph::new(body)
                        .style(Style::default().fg(FG))
                        .wrap(Wrap { trim: false }),
                    inner,
                );
                return;
            }
            Dialog::Picture { input, .. } => (
                "Change picture",
                format!(
                    "{input}▏\n\nAn emoji, or a JPEG, PNG, or WebP's path (square, at most 1024 px a side and 512 KiB). Empty removes the picture.\n\nEnter save · Esc cancel"
                ),
                false,
            ),
            Dialog::Managers(managers) => {
                managers.draw(frame, &self.model);
                return;
            }
            Dialog::Usage(view) => {
                let info = self.model.infos.get(&view.topic);
                let title = self
                    .model
                    .topic(&view.topic)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                let choices = self.usage_choices(&view.topic);
                view.draw(
                    frame,
                    &title,
                    info.and_then(|i| i.read.as_ref()),
                    info.and_then(|i| i.error.as_deref()),
                    choices.as_ref().map(|(c, _)| c),
                    now_ms(),
                );
                return;
            }
            Dialog::Rename { name, .. } => (
                "Rename",
                format!("{name}▏\n\nEnter rename · an empty name restores its own · Esc cancel"),
                false,
            ),
            Dialog::Delete { topics } => {
                let names: Vec<String> = topics
                    .iter()
                    .filter_map(|t| self.model.topic(t))
                    .map(|t| t.title.clone())
                    .collect();
                (
                    "Delete",
                    format!(
                        "Delete {}? Its agent stops once idle and its conversation goes; its files stay.\n\nEnter or y delete · Esc cancel",
                        names.join(", ")
                    ),
                    true,
                )
            }
            Dialog::Confirm { title, body, .. } => (
                title.as_str(),
                format!("{body}\n\nEnter or y confirm · Esc cancel"),
                true,
            ),
            Dialog::Stop { topic } => {
                let name = self
                    .model
                    .topic(topic)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                let force = self
                    .model
                    .topic(topic)
                    .and_then(|t| t.stopping_ms)
                    .is_some();
                (
                    if force { "Force stop" } else { "Stop" },
                    format!(
                        "{} {name}? Its conversation stays and can be resumed.\n\nEnter or y {} · Esc cancel",
                        if force { "Force stop" } else { "Stop" },
                        if force { "force stop" } else { "stop" }
                    ),
                    true,
                )
            }
        };
        // As tall as its words, wrapped inside the frame and its padding.
        let width = 64.min(frame.area().width);
        let height = rows_wrapped(&body, usize::from(width.saturating_sub(4))) as u16 + 2;
        let inner = if danger {
            crate::dialog::modal_colored(frame, title, width, height, RED)
        } else {
            crate::dialog::modal(frame, title, width, height)
        };
        frame.render_widget(
            Paragraph::new(body)
                .style(Style::default().fg(FG))
                .wrap(Wrap { trim: false }),
            inner,
        );
    }
}

/// How many rows `text` takes wrapped at word boundaries to `width` columns.
fn rows_wrapped(text: &str, width: usize) -> usize {
    let width = width.max(1);
    text.split('\n')
        .map(|line| {
            let mut rows = 1;
            let mut used = 0;
            for word in line.split(' ') {
                let w = word.width();
                let needed = if used == 0 { w } else { used + 1 + w };
                if needed <= width || used == 0 {
                    used = needed;
                } else {
                    rows += 1;
                    used = w;
                }
                while used > width {
                    rows += 1;
                    used -= width;
                }
            }
            rows
        })
        .sum()
}

/// Hints, `·`-separated, that fit in `width` columns: whole ones from the
/// start, and the last (`? keys`) kept while any other fits beside it.
fn fit_hints(hints: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    if hints.width() <= width {
        return hints.to_owned();
    }
    let parts: Vec<&str> = hints.split(" · ").collect();
    let Some((last, rest)) = parts.split_last() else {
        return String::new();
    };
    let mut kept: Vec<&str> = Vec::new();
    for part in rest {
        let mut next = kept.clone();
        next.push(part);
        next.push(last);
        if next.join(" · ").width() > width {
            break;
        }
        kept.push(part);
    }
    if kept.is_empty() {
        return if last.width() <= width {
            (*last).to_owned()
        } else {
            String::new()
        };
    }
    kept.push(last);
    kept.join(" · ")
}

/// The hashes a chat may name an agent's conversation by: its own key's on
/// the agent's worker, and on a coordinator the key wrapped with that
/// worker's id (`fleet_key`).
pub(crate) fn conversation_hashes(key: &str, own_worker: Option<&str>) -> Vec<String> {
    use vendetta_protocol::reference::conversation_hash;
    let mut hashes = vec![conversation_hash(key)];
    if vendetta_protocol::worker_identity(key).is_none()
        && let Some(fleet) = own_worker.and_then(|own| vendetta_protocol::worker_key(own, key))
    {
        hashes.push(conversation_hash(&fleet));
    }
    hashes
}

#[cfg(test)]
pub(crate) mod tests;

impl Drop for ChatView {
    fn drop(&mut self) {
        self.save_drafts();
    }
}
