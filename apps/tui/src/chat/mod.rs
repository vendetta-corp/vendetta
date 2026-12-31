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
pub(crate) mod chat_move;
pub(crate) mod composer;
mod drafts;
pub(crate) mod editor;
pub(crate) mod find;
mod group;
pub(crate) mod help;
pub(crate) mod hosts;
pub(crate) mod images;
mod jobs;
pub(crate) mod keymap;
pub(crate) mod list;
mod live;
pub(crate) mod markdown;
pub(crate) mod model;
pub(crate) mod naming;
pub(crate) mod nav;
pub(crate) mod presence;
mod queue;
pub(crate) mod reader;
mod reading;
mod saved;
pub(crate) mod session;
mod snooze;
pub(crate) mod transcript;
pub(crate) mod usage;
pub(crate) mod waiting;

use crossterm::event::KeyEvent;
use model::{Changed, Model};
pub(crate) use naming::{ByChat, ChatName, KeyNames};
use ratatui::prelude::Rect;
use session::{Link, Plan, Session};
use std::collections::HashSet;
use std::sync::mpsc;

use crate::approvals::Reading;
use cards::CardHit;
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
    /// The chat's background jobs, read while they show.
    Jobs(jobs::JobsDialog),
    /// The chat's picture: an emoji or an image's path typed; empty removes it.
    Picture {
        topic: String,
        input: String,
    },
    /// The chat's managers: those it has, checked, then the agents that could be.
    Managers(chat_actions::Managers),
    /// Who is in a group.
    Agents(group::Agents),
    /// A new group.
    NewGroup(group::NewGroup),
    /// Snooze's choices, and a typed time.
    Snooze(snooze::Snooze),
    /// Moving a chat to another computer.
    Move(chat_move::MoveDialog),
    /// What to connect to.
    Hosts(hosts::Picker),
    /// A card's button that asks first: what is read, then what pressing it sends.
    Press {
        topic: Option<String>,
        message: String,
        data: String,
        /// The exact Always allow rule text shown when opened; None for a plain Allow.
        says: Option<String>,
        opened: std::time::Instant,
        reading: Box<Reading>,
        always: bool,
    },
    /// Optional words sent with a plan's Reject or an approval's Deny.
    DenyWords {
        topic: Option<String>,
        message: String,
        data: String,
        title: String,
        prompt: String,
        action: String,
        words: String,
    },
    /// A chat menu action that asks first: its words, then the request.
    Confirm {
        topic: String,
        title: String,
        body: String,
        action: &'static str,
        args: serde_json::Value,
        /// What its toast names.
        subject: vendetta_kit::agent_toasts::ToastSubject,
    },
}

/// A chat's lifecycle and git, as the By state view groups and shows it.
#[derive(Clone, Debug)]
pub(crate) struct Lifecycle {
    /// The chat's topic ID.
    pub topic: String,
    pub snoozed_until_ms: Option<i64>,
    pub settled: bool,
    pub git: Option<vendetta_app_wire::TopicGit>,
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
    /// New agent in this project of the sharer's, by their display name.
    NewSharedAgent {
        project: String,
        by: String,
    },
    /// The open chat's agent's terminal pane, and the worker it runs on when
    /// another's.
    Terminal {
        chat: ChatName,
        worker: Option<String>,
    },
    Switcher,
    /// Back to the agents, Chats kept, the open chat's agent selected: none
    /// with no chat open.
    Hide {
        chat: Option<ChatName>,
    },
    History,
    Overview,
    Tasks,
    Calendar,
    Schedules,
    /// A key of the list's, which the preview's chat has none of: the
    /// Chats view takes it.
    ToChats(KeyEvent),
    /// The team model and effort of the agent this chat is, as the
    /// switcher's dialog sets them.
    TeamChoices {
        chat: ChatName,
        /// The chat's name, the dialog's title.
        name: String,
    },
    /// Connect Chats to this one, as the owner picked.
    Connect(hosts::Host),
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
fn planning(
    wake: Option<mpsc::SyncSender<()>>,
    chosen: Option<hosts::Chosen>,
) -> mpsc::Receiver<Plan> {
    // Tests never ask the worker of whoever runs them.
    if cfg!(test) {
        let (sender, receiver) = mpsc::channel();
        std::mem::forget(sender);
        return receiver;
    }
    crate::background(move || {
        let plan = session::plan(chosen.as_ref());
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
    /// Which of its lines are on screen, no note or marker over them.
    seen: std::ops::Range<usize>,
}

pub(crate) struct ChatView {
    start: Start,
    /// What the owner named to connect to; none, this computer.
    chosen: Option<hosts::Chosen>,
    /// The conversation last asked for whose chat was not listed.
    sought: Option<String>,
    /// Its message box takes the keys once it is.
    write_sought: bool,
    /// What `chosen` is, once found: the coordinator or another computer.
    host: Option<hosts::Host>,
    /// It has answered since it was chosen.
    reached: bool,
    /// Why it can't be reached, to say with the others; once each choice.
    offer: Option<String>,
    offered: bool,
    /// The owner left it for another computer, and it has not linked again.
    left: bool,
    /// The picker's computers, read off the loop.
    hosts_read: Option<mpsc::Receiver<Result<Vec<hosts::Host>, String>>>,
    pub model: Model,
    keys: ChatKeys,
    /// Alt+Shift+E asked for the owner's editor; the loop runs it.
    edit_wanted: bool,
    /// `[tui] chat_width`.
    chat_width: usize,
    /// `[tui] show_live_diffs`.
    show_live_diffs: bool,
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
    /// The card a digit answered when last drawn, and since when it stands there:
    /// none for one the owner selected.
    asked: Option<(CardHit, Option<std::time::Instant>)>,
    /// The owner moved the selection since the last frame.
    moved: bool,
    /// How long a card that just came takes no digit.
    answer_guard: std::time::Duration,
    /// The transcript's height when last drawn.
    height: usize,
    /// Lines above the transcript that take its own, as drawn last.
    notes: usize,
    /// Where the transcript and the list were last drawn, for the wheel.
    transcript_area: Rect,
    list_area: Rect,
    /// The owner is at the chooser, and saw the open chat when last asked.
    here: bool,
    /// Its terminal has the focus, or never says.
    in_front: bool,
    looked: bool,
    /// The preview's keys: in the message box's place while it is idle,
    /// and on its top rule while it is written in.
    panel_hint: Option<(String, String)>,
    wake: Option<mpsc::SyncSender<()>>,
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
/// How long a card that just came takes no digit, so one meant for what was
/// there never answers it; tests set `VENDETTA_TEST_ANSWER_GUARD_MS`.
fn answer_guard() -> std::time::Duration {
    std::time::Duration::from_millis(
        std::env::var("VENDETTA_TEST_ANSWER_GUARD_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .unwrap_or(vendetta_kit::constants::ANSWER_GUARD_MS as u64),
    )
}

/// Makes the web links shown OSC 8 hyperlinks, a cell at a time so any
/// cell the terminal redraws alone stays one: terminals that read them open
/// the link on a click, the rest ignore them. `origin` is which transcript
/// line each of `area`'s rows shows.
mod draw;
mod input;
mod messaging;
mod state;

use vendetta_protocol::now_ms_i64 as now_ms;

impl ChatView {
    /// Starts reading where to connect; the link follows on its own thread.
    pub(crate) fn new(config: &crate::config::Config, wake: Option<mpsc::SyncSender<()>>) -> Self {
        let mut view = Self::with(
            Start::Planning(planning(wake.clone(), config.host.clone())),
            Model::new(None),
            config,
            wake,
        );
        // Another's are read once it is known which it is.
        if view.chosen.is_none() {
            view.drafts = drafts::Drafts::of_state(None);
        }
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
            chosen: config.host.clone(),
            sought: None,
            write_sought: false,
            host: None,
            reached: false,
            offer: None,
            offered: false,
            left: false,
            hosts_read: None,
            model,
            keys: config.keys.chat.clone(),
            edit_wanted: false,
            chat_width: config.chat_width.into(),
            show_live_diffs: config.show_live_diffs,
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
            asked: None,
            moved: false,
            answer_guard: answer_guard(),
            height: 0,
            notes: 0,
            transcript_area: Rect::default(),
            list_area: Rect::default(),
            here: false,
            in_front: true,
            looked: false,
            panel_hint: None,
            images: images::Images::new(wake.clone()),
            wake,
            clipboard: None,
        }
    }

    /// The chats deleted since last asked.
    pub(crate) fn take_deleted(&mut self) -> Vec<ChatName> {
        std::mem::take(&mut self.model.deleted)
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
                    off.again = Some(planning(self.wake.clone(), self.chosen.clone()));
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
            Some(Plan::Ready(mut settings)) => {
                settings.live_diffs = self.show_live_diffs;
                self.host = settings.host.clone();
                let left = std::mem::take(&mut self.left);
                let keep = settings.keep;
                if keep && !left {
                    let id = self.host.as_ref().map(|host| host.id.as_str());
                    self.drafts = drafts::Drafts::of_state(id);
                }
                let own_worker = settings.own_worker.clone().or(self.model.own_worker.take());
                let device = settings.device.clone();
                let session = Session::start(*settings, self.wake.clone());
                if left {
                    self.model.back_on(session.resume.clone());
                } else {
                    // A chat asked for while the link was being planned.
                    let wanted = self.model.wanted.take();
                    self.model = Model::new(Some(session.resume.clone()));
                    self.model.wanted = wanted;
                    if keep {
                        let id = self.host.as_ref().map(|host| host.id.as_str());
                        self.model.waiting = waiting::Waiting::of_state(id);
                    }
                }
                self.model.own_worker = own_worker;
                self.model.known_as(device);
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
        changed.link |= self.poll_hosts();
        // Usage & context stays current while it shows, a model or effort that changed at once.
        if let Some(Dialog::Usage(view)) = &self.dialog {
            let topic = view.topic.clone();
            let asked = self.model.infos.get(&topic).map_or(0, |i| i.asked_ms);
            if self.model.online()
                && (self.model.info_moved(&topic) || now_ms() - asked >= usage::REREAD_MS)
            {
                self.model.read_info(&topic);
            }
        }
        if let Some(Dialog::Jobs(view)) = &self.dialog
            && self.in_front
            && self.model.online()
        {
            view.keep(&mut self.model, now_ms());
        }
        let on_screen = self.in_front && !self.model.log.shown && !self.transcript_area.is_empty();
        self.model.keep_info(on_screen);
        self.model.sync_live_text(on_screen);
        self.model.ask_busy_tool_details_again();
        self.model.log_again();
        changed.merge(self.model.send_rested());
        self.model.poll_moves(now_ms());
        if self.model.live_due() {
            self.generation += 1;
            changed.open = true;
        }
        let delivered = self.deliver();
        self.settle(changed) || delivered
    }

    fn absorb(&mut self, incoming: session::Incoming, changed: &mut Changed) {
        let mut applied = self.model.apply(incoming);
        if self.open_sought() {
            applied.list = true;
            applied.open = true;
        }
        for (topic, text) in std::mem::take(&mut self.model.returned) {
            self.give_back(&topic, text);
        }
        for answered in std::mem::take(&mut self.model.jobs_answers) {
            if let Some(Dialog::Jobs(view)) = &mut self.dialog {
                let chat = self.model.topic(&view.topic);
                view.take(answered, chat, now_ms());
            }
        }
        // Only what the chat on screen shows is built again.
        if if self.model.log.shown {
            applied.log_open
        } else {
            applied.open
        } {
            self.generation += 1;
        }
        changed.list |= applied.list;
        changed.open |= applied.open;
        changed.link |= applied.link;
        changed.log |= applied.log;
        changed.log_open |= applied.log_open;
    }

    /// Sends what the model asked to and keeps the list and read markers up
    /// with what changed; true when something changed to draw.
    fn settle(&mut self, mut changed: Changed) -> bool {
        if changed.open {
            self.model.draw_live();
        }
        self.model.log_ask();
        self.flush();
        if changed.any() {
            self.refresh_menu();
        }
        // Replies for an open Move dialog (or a failed "Stay on NAME" from the menu).
        for reply in std::mem::take(&mut self.model.move_replies) {
            if let Some(Dialog::Move(dialog)) = &mut self.dialog {
                let topic = dialog.topic.clone();
                let (close, need_projects, follow_up) = dialog.on_reply(reply, now_ms());
                if close {
                    self.dialog = None;
                }
                if let Some(attempt) = need_projects {
                    self.model.load_move_projects(&topic, attempt);
                }
                if let Some(action) = follow_up {
                    self.run_move_action(action);
                }
            } else if let chat_move::MoveReply::Moved {
                topic,
                ok: false,
                uncertain,
                message,
                ..
            } = reply
            {
                let text = if uncertain {
                    format!("{message} {}", chat_move::UNCERTAIN_HINT)
                } else {
                    message
                };
                self.model.toast = Some((text, true));
                if uncertain {
                    self.model
                        .move_agent(&topic, 0, None, None, None, None, false, None);
                }
            }
        }
        self.take_made_groups();
        // A restart refused as busy asks before forcing it, as Ctrl+r does.
        if let Some((topic, subject, mut args)) = self.model.force_restart.take() {
            args["force"] = true.into();
            let (title, body) = match args["headless"].as_bool() {
                Some(true) => (
                    "Go on headless?".into(),
                    vendetta_kit::restart::force_switch_prompt(true).into(),
                ),
                Some(false) => (
                    "Go on in a terminal?".into(),
                    vendetta_kit::restart::force_switch_prompt(false).into(),
                ),
                None => (
                    match &subject.login {
                        Some(login) => vendetta_kit::restart::question(
                            &subject.name,
                            None,
                            Some(login.as_str()),
                        ),
                        None => "Force restart?".into(),
                    },
                    vendetta_kit::restart::FORCE_RESTART_PROMPT.into(),
                ),
            };
            self.dialog = Some(Dialog::Confirm {
                args,
                topic,
                title,
                body,
                action: "restart",
                subject,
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
        self.look(changed.open) || changed.any()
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

    pub(crate) fn take_follow(&mut self) -> Option<(String, String)> {
        self.model.follow.take()
    }

    /// The open chat's terminal pane, for Ctrl+O.
    pub(crate) fn terminal(&mut self) -> Outcome {
        let Some(topic) = self.open() else {
            return Outcome::Stay;
        };
        if topic.group_chat.is_some() {
            self.model.toast = Some((vendetta_kit::group::NO_TERMINAL.into(), false));
            return Outcome::Stay;
        }
        if topic.headless {
            self.model.toast = Some((
                "This agent runs headless, with no terminal to open.".into(),
                true,
            ));
            return Outcome::Stay;
        }
        Outcome::Terminal {
            chat: ChatName::of(topic),
            worker: match &topic.worker {
                Some(worker) if self.own_worker() == Some(worker.id.as_str()) => None,
                Some(worker) => Some(worker.name.clone()),
                // Of the computer Chats is on.
                None => self.elsewhere(),
            },
        }
    }

    pub(super) fn run_move_action(&mut self, action: chat_move::Action) {
        match action {
            chat_move::Action::Stay => {}
            chat_move::Action::Close => self.dialog = None,
            chat_move::Action::Move {
                topic,
                attempt,
                to,
                from,
                knowing,
                project,
                stop,
            } => {
                self.model.move_agent(
                    &topic,
                    attempt,
                    Some(to),
                    from,
                    knowing,
                    project,
                    false,
                    stop,
                );
            }
            chat_move::Action::CheckStatus { topic, from } => {
                self.model
                    .move_agent(&topic, 0, None, from, None, None, false, None);
            }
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
        view.answer_guard = std::time::Duration::ZERO;
        view.rebuild();
        view
    }

    /// Tests: what the view asked to send.
    #[cfg(test)]
    pub(crate) fn outbox(&self) -> &[serde_json::Value] {
        &self.model.outbox
    }

    // MARK: The switcher's preview
}

#[cfg(test)]
pub(in crate::chat) use draw::{fit_hints, rows_wrapped};
#[cfg(test)]
pub(crate) mod tests;

impl Drop for ChatView {
    fn drop(&mut self) {
        self.save_drafts();
    }
}
