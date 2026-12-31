//! The chat view's state: the kit's chat engine fed the link's frames, the
//! link's state, and what this device keeps per chat (its transcript view and
//! draft). Requests go out through `outbox` as the apps send them; what a
//! frame changed comes back as [`Changed`], so the view redraws only that.
use super::session::{Incoming, Link, Resume};
use super::transcript::{ToolDetailState, TranscriptView};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vendetta_app_wire::{ToolDetailResult, ToolStatus};
use vendetta_kit::agent_toasts::ToastSubject;
use vendetta_kit::chat::{Chat, Effect, RequestResult};
use vendetta_kit::chat_row::Busy;
use vendetta_kit::connect::Endpoints;
use vendetta_kit::models::{AgentState, Topic};
use vendetta_kit::start::{KitStartPlace, start_place, start_view};
use vendetta_ui_common::icons::IconSet;

pub(crate) mod live;
pub(crate) mod log;
pub(crate) use log::Name;
mod outgoing;
pub(crate) use outgoing::Arrived;

/// How many rows an open chat's window holds at first, and grows by.
pub(crate) const WINDOW: usize = 60;

/// What this device keeps of one chat while the TUI runs.
#[derive(Default)]
pub(crate) struct ChatUi {
    pub view: TranscriptView,
    pub draft: String,
    /// The message the composer replies to, and its quote.
    pub reply_to: Option<(String, String)>,
    /// What the draft names with @.
    pub mentioned: Vec<super::composer::Mention>,
    /// How many of the newest rows the transcript shows.
    pub window: usize,
}

/// What one report changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changed {
    /// The chat list: titles, states, unread counts, order.
    pub list: bool,
    /// The open chat's messages, queue, or header.
    pub open: bool,
    /// The link's state or endpoint.
    pub link: bool,
    /// All chats: its list.
    pub log: bool,
    /// What the chat open there shows.
    pub log_open: bool,
}

impl Changed {
    pub(crate) fn any(self) -> bool {
        self.list || self.open || self.link || self.log || self.log_open
    }

    pub(crate) fn merge(&mut self, other: Changed) {
        self.list |= other.list;
        self.open |= other.open;
        self.link |= other.link;
        self.log |= other.log;
        self.log_open |= other.log_open;
    }
}

/// A request awaiting its result, by its `request` id.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pending {
    Commands(String),
    Rename(String),
    Delete(String),
    Stop(String),
    ForceStop(String),
    Interrupt(String),
    Queue(String),
    /// A message for after the turn, with its words: refused, they go back to the message box.
    AfterTurn(String, String),
    /// A shared chat's other people, for the @ menu.
    People(String),
    /// A note to a shared chat's people.
    Note(String),
    /// An `agents` action from the chat menu or its dialogs: the chat, the
    /// action, what its toast names (`agent_toasts`), and its arguments.
    Agent(String, String, ToastSubject, Value),
    /// A new group chat, by its id.
    NewGroup(String),
    /// Whom the owner can add to a group.
    Invites,
    /// A plugin's item in the chat menu: the chat, the plugin.
    Plugin(String, String),
    /// Usage & context's read of a chat's agent.
    Info(String),
    /// A read of a chat's background jobs, or of the one named in full.
    Jobs(String, Option<String>),
    /// A running agent's new model or effort: the chat, its provider.
    Choice(String, String),
    /// Moving a chat to another computer, or polling how a move stands.
    Move {
        topic: String,
        attempt: u64,
        to: Option<String>,
        from: Option<String>,
    },
    /// Listing the owner's projects after a `project_unknown` move refusal.
    MoveProjects {
        topic: String,
        attempt: u64,
    },
}

/// What a read of a chat's background jobs said, `job` the one asked in full.
pub(crate) struct JobsAnswer {
    pub topic: String,
    pub job: Option<String>,
    pub answer: vendetta_kit::agent_jobs::Answer,
}

/// Usage & context for one chat.
#[derive(Default)]
pub(crate) struct Info {
    pub read: Option<(super::usage::Info, i64)>,
    pub error: Option<String>,
    /// When the last read went.
    pub asked_ms: i64,
    /// Its chat's as the last read went.
    pub moment: Option<Moment>,
}

/// What an agent runs on, and how full its context is, may have changed once this has: its turns
/// begin and end, and the server says the rest.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Moment {
    choice_ms: Option<i64>,
    running: bool,
}

impl Moment {
    fn of(topic: &Topic) -> Moment {
        Moment {
            choice_ms: topic.choice_ms,
            running: topic.state == AgentState::Running,
        }
    }
}

struct Request {
    kind: Pending,
    /// A stop or interrupt goes again once when its connection drops
    /// unanswered (docs/app-protocol.md, Requests): its frame, and whether
    /// it went again.
    again: Option<(Value, bool)>,
}

/// A `tool_detail` request in flight: a read, so one refused as busy goes
/// again under the same ID after the kit's pauses.
struct ToolAsk {
    topic: String,
    key: String,
    /// Busy refusals so far.
    tries: usize,
    /// When it goes again, while it waits for that.
    due: Option<std::time::Instant>,
}

pub(crate) struct Model {
    pub chat: Chat,
    pub link: Link,
    /// What the server says of its workers, as the kit holds it: what is out of reach.
    pub endpoints: Option<Endpoints>,
    /// The fleet's workers with their OS and icon, as the last frame named them.
    pub workers: Vec<vendetta_app_wire::WorkerAddress>,
    /// This server's own worker ID (`self_worker` from snapshot/welcome).
    pub self_worker: Option<String>,
    /// Chats currently moving to another computer.
    pub moving: HashMap<String, super::chat_move::MovingChat>,
    /// Chats whose move status was already checked on open.
    move_checked: HashSet<String>,
    /// True once this connection's server refused `agents move` as unsupported.
    pub move_unsupported: bool,
    /// Replies queued for an open `MoveDialog`.
    pub move_replies: Vec<super::chat_move::MoveReply>,
    /// The chat shown, by topic.
    pub open: Option<String>,
    pub chats: HashMap<String, ChatUi>,
    /// All chats.
    pub log: log::Log,
    /// The open tasks the @ menu offers: ID, title, project.
    pub tasks: Vec<(String, String, String)>,
    /// The plugins' contributions, as the last `ui` frame listed them.
    pub contributions: Vec<Value>,
    /// Usage & context by chat: the last reply read and when, and why the
    /// last read failed.
    pub infos: HashMap<String, Info>,
    /// Answers for the view's jobs dialog, which keeps them only while it shows.
    pub(super) jobs_answers: Vec<JobsAnswer>,
    /// A plugin page an action's result asked to open: plugin, page.
    pub follow: Option<(String, String)>,
    /// What became of new groups: each one's chat, or why there is none.
    pub(super) made_groups: Vec<Result<String, String>>,
    /// Whom the owner can add to a group, or why that can't be read; none while it is asked.
    pub(super) invites: Option<Result<Vec<vendetta_app_wire::GroupInvite>, String>>,
    /// The chat whose restart the worker refused as busy, with its optional
    /// `headless` target: the view asks whether to force it.
    pub force_restart: Option<(String, ToastSubject, Value)>,
    tasks_asked: bool,
    /// Each chat's slash commands, as `agents commands` listed them.
    pub commands: HashMap<String, Vec<(String, String)>>,
    /// A shared chat's other people, name and display name, as `notes
    /// people` listed them once the chat opened.
    pub people: HashMap<String, Vec<(String, String)>>,
    /// Chats a note went to, for the view to empty their composer.
    pub notes_sent: Vec<String>,
    /// Frames to write, taken by the view.
    pub outbox: Vec<Value>,
    /// What the owner should read: words, and whether they warn.
    pub toast: Option<(String, bool)>,
    /// By topic, the words of messages for after the turn that were refused: the message box has them again.
    pub(super) returned: Vec<(String, String)>,
    /// An agent whose chat to open once the app lists it: a new one.
    pub wanted: Option<(super::KeyNames, std::time::Instant)>,
    /// A chat to open once the app lists it: a group just made.
    pub(super) wanted_topic: Option<(String, std::time::Instant)>,
    /// The id each new group's content was asked for by, until it is known to be made: the same
    /// again is one group, however often its answer is lost and its dialog closed.
    pub(super) group_ids: HashMap<String, String>,
    /// The open chat was opened and not seen since.
    pub opened: bool,
    /// Chats deleted while connected, for the chooser's rows to drop.
    pub deleted: Vec<super::ChatName>,
    /// This worker's id in its coordinator's fleet, which wraps its
    /// conversations' keys there.
    pub own_worker: Option<String>,
    resume: Option<Arc<Mutex<Resume>>>,
    requests: HashMap<String, Request>,
    ids: u64,
    /// Sends waiting on their uploads, by client ID.
    sending: HashMap<String, outgoing::Sending>,
    /// What each send leaves to do once taken or refused, by client ID.
    leftover: HashMap<String, outgoing::Leftover>,
    /// The files and mentions of the newest sends, by client ID, for Send
    /// again while the chooser runs: at most `outgoing::SENDS_KEPT`.
    resendable: std::collections::VecDeque<(String, outgoing::Resend)>,
    /// The files behind the owner's own messages' local blobs, by blob ID.
    local_files: HashMap<String, std::path::PathBuf>,
    /// Blobs fetched to open or preview, by blob ID.
    fetching: HashMap<String, outgoing::Fetching>,
    /// `media` requests to open what they answer.
    opening_media: HashSet<String>,
    /// In-flight `tool_detail` requests by `request` ID.
    tool_detail_requests: HashMap<String, ToolAsk>,
    /// Messages that wait for their server, and whether those of chats not listed were told.
    pub waiting: super::waiting::Waiting,
    /// How many messages wait for chats not listed in files no chooser shows, and how many were said.
    others: usize,
    others_told: usize,
    /// The chats whose waiting messages were just refused, until they go again.
    resting: HashMap<String, Instant>,
    /// Images whose preview was asked for.
    previews_asked: HashSet<String>,
    /// What arrived for the view to open or preview, taken by it.
    pub arrived: Vec<Arrived>,
    /// Where fetched attachments are kept to open, privately.
    pub open_folder: std::path::PathBuf,
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// The text a `result` failed with.
fn failure(frame: &Value) -> String {
    frame["message"]
        .as_str()
        .unwrap_or("Vendetta refused it")
        .to_owned()
}

impl Model {
    pub(crate) fn new(resume: Option<Arc<Mutex<Resume>>>) -> Self {
        Self {
            chat: Chat::new(),
            link: Link::Connecting,
            endpoints: None,
            workers: Vec::new(),
            self_worker: None,
            moving: HashMap::new(),
            move_checked: HashSet::new(),
            move_unsupported: false,
            move_replies: Vec::new(),
            open: None,
            chats: HashMap::new(),
            log: log::Log::default(),
            commands: HashMap::new(),
            people: HashMap::new(),
            notes_sent: Vec::new(),
            tasks: Vec::new(),
            contributions: Vec::new(),
            infos: HashMap::new(),
            jobs_answers: Vec::new(),
            follow: None,
            force_restart: None,
            made_groups: Vec::new(),
            invites: None,
            wanted_topic: None,
            group_ids: HashMap::new(),
            tasks_asked: false,
            outbox: Vec::new(),
            toast: None,
            returned: Vec::new(),
            wanted: None,
            opened: false,
            deleted: Vec::new(),
            own_worker: None,
            resume,
            requests: HashMap::new(),
            sending: HashMap::new(),
            leftover: HashMap::new(),
            resendable: std::collections::VecDeque::new(),
            local_files: HashMap::new(),
            fetching: HashMap::new(),
            opening_media: HashSet::new(),
            tool_detail_requests: HashMap::new(),
            waiting: super::waiting::Waiting::default(),
            others: 0,
            others_told: 0,
            resting: HashMap::new(),
            previews_asked: HashSet::new(),
            arrived: Vec::new(),
            open_folder: crate::chat::attach::folder("open"),
            ids: 0,
        }
    }

    /// An ID unique on this device, across runs: for a send's `client_id`
    /// and a request's `request`.
    pub(crate) fn next_id(&mut self, prefix: &str) -> String {
        self.ids += 1;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{prefix}-{}-{nanos:x}-{}", std::process::id(), self.ids)
    }

    pub(crate) fn online(&self) -> bool {
        self.link == Link::Online
    }

    pub(crate) fn topic(&self, id: &str) -> Option<&Topic> {
        self.chat.state.topics.get(id)
    }

    pub(crate) fn ui(&mut self, topic: &str) -> &mut ChatUi {
        self.chats
            .entry(topic.to_owned())
            .or_insert_with(|| ChatUi {
                window: WINDOW,
                ..ChatUi::default()
            })
    }

    /// The note in the composer's place when a chat is out of reach, and
    /// read-only (docs/app-protocol.md, Workers), as the kit's endpoints say.
    pub(crate) fn unreachable(&self, topic: &Topic) -> Option<String> {
        let worker = topic.worker.as_ref()?;
        let endpoints = self.endpoints.as_ref()?;
        endpoints
            .worker_unreachable(Some(&worker.id))
            .then(|| endpoints.unreachable_note(&worker.name))
    }

    /// Whether `topic` can move (the kit's single rule across web, iPhone, and terminal).
    pub(crate) fn can_move(&self, topic: &Topic) -> bool {
        let harnesses: Vec<vendetta_app_wire::Harness> = topic
            .provider
            .as_deref()
            .filter(|p| crate::harnesses::has(p, vendetta_protocol::Capability::Moves))
            .map(|p| vendetta_app_wire::Harness {
                id: p.to_owned(),
                name: p.to_owned(),
                logo: None,
                capabilities: vec!["moves".into()],
                efforts: vec![],
                launchable: true,
                running: true,
            })
            .into_iter()
            .collect();
        vendetta_kit::chat_move::can_move_chat(
            &self.workers,
            &harnesses,
            topic.provider.as_deref(),
            topic.worker.as_ref().map(|w| w.id.as_str()),
            self.self_worker.as_deref(),
            topic.master,
            topic.sandbox.is_some(),
            topic.declared.is_some(),
            topic.shared.is_some(),
            topic.start.is_some(),
            self.move_unsupported,
            self.moving.contains_key(&topic.id),
        )
    }

    /// Banner shown above the composer while a chat waits for its turn or background work to end.
    pub(crate) fn waiting_move_note(&self, topic: &Topic) -> Option<String> {
        let moving = self
            .moving
            .get(&topic.id)
            .filter(|m| m.state.as_deref() == Some("waiting"))?;
        let b = vendetta_kit::chat_move::banner(
            &moving.to,
            moving.from.as_deref(),
            moving.state.as_deref(),
            moving.waiting.as_deref(),
            moving.trouble.as_deref(),
        );
        Some(match b.trouble {
            Some(trouble) => format!("{} {trouble}", b.title),
            None => b.title,
        })
    }

    /// The note in the composer's place: its move under way (once moving, not waiting), its deletion that waits, why it is out of reach, else why a group takes nothing more.
    pub(crate) fn read_only(&self, topic: &Topic) -> Option<String> {
        if let Some(moving) = self
            .moving
            .get(&topic.id)
            .filter(|m| m.state.as_deref() != Some("waiting"))
        {
            let b = vendetta_kit::chat_move::banner(
                &moving.to,
                moving.from.as_deref(),
                moving.state.as_deref(),
                moving.waiting.as_deref(),
                moving.trouble.as_deref(),
            );
            return Some(match b.trouble {
                Some(trouble) => format!("{} {trouble}", b.title),
                None => b.title,
            });
        }
        let deletion = topic.deletion_note().filter(|note| note.instead);
        let closed = || topic.group_chat.as_ref()?.out_of_use.clone();
        deletion
            .map(|note| note.text)
            .or_else(|| self.unreachable(topic))
            .or_else(closed)
    }

    /// Where a chat's agent runs, or its start will (`start_place`).
    pub(crate) fn place(&self, topic: &Topic) -> KitStartPlace {
        let to = topic.start.as_ref().map(|s| start_place(s, &self.workers));
        if let Some(to) = to.filter(|to| to.host.is_some()) {
            return to;
        }
        let worker = topic.worker.as_ref();
        let known = worker.and_then(|w| self.workers.iter().find(|known| known.id == w.id));
        KitStartPlace {
            host: known
                .map(|known| &known.name)
                .or_else(|| worker.map(|worker| &worker.name))
                .cloned(),
            sandbox: None,
            run: known.and_then(|known| known.run.clone()),
        }
    }

    /// What stands for the computer `place` names: a run's mark, else its
    /// worker's icon; none where fonts lack it.
    pub(crate) fn mark(&self, place: &KitStartPlace, icons: &IconSet) -> Option<String> {
        if let Some(run) = &place.run {
            return icons.glyph(&run.glyph).map(str::to_owned);
        }
        icons.worker(&self.worker_icon(place)?).map(str::to_owned)
    }

    /// The icon of the worker `place` names, as the kit picks it from the
    /// worker's OS and the owner's choice; none off a coordinator.
    pub(crate) fn worker_icon(&self, place: &KitStartPlace) -> Option<String> {
        let host = place.host.as_ref()?;
        let known = self.workers.iter().find(|known| known.name == *host);
        Some(vendetta_kit::names::worker_icon(
            known.map_or("", |known| known.os.as_str()),
            known.and_then(|known| known.icon.clone()),
        ))
    }

    // MARK: Reports

    /// Takes one report of the link.
    pub(crate) fn apply(&mut self, incoming: Incoming) -> Changed {
        match incoming {
            Incoming::Link(link) => self.link_changed(link),
            Incoming::Frame(frame) => self.frame(&frame),
            Incoming::Endpoint(reach) => {
                self.endpoints = Some(*reach);
                // What waited for a computer now linked goes.
                self.send_waiting();
                Changed {
                    list: true,
                    open: true,
                    link: true,
                    ..Changed::default()
                }
            }
            Incoming::Paired { device, error } => {
                self.known_as(device);
                if let Some(error) = error {
                    self.toast = Some((
                        format!("Paired, but the device could not be kept: {error}"),
                        true,
                    ));
                }
                Changed {
                    link: true,
                    ..Changed::default()
                }
            }
        }
    }

    /// This device, as the server knows it; empty until it is paired.
    pub(crate) fn known_as(&mut self, device: String) {
        if !device.is_empty() {
            self.chat.state.device = Some(device);
        }
    }

    fn link_changed(&mut self, link: Link) -> Changed {
        let mut changed = Changed {
            link: true,
            ..Changed::default()
        };
        if (link == Link::Online) != self.online() {
            changed.log = self.log_link(link == Link::Online);
            changed.merge(self.live_link(link == Link::Online));
        }
        if link != Link::Online && self.link == Link::Online {
            // Sends the old connection carried hear nothing more: each goes again on the next.
            self.hold_uploading();
            let failed = self.chat.fail_unconfirmed_except(&[]);
            changed.open |= !failed.is_empty();
            for client_id in failed {
                self.keep_here(&client_id);
            }
            let dropped: Vec<String> = self
                .requests
                .iter()
                .filter(|(_, r)| r.again.as_ref().is_none_or(|(_, sent)| *sent))
                .map(|(id, _)| id.clone())
                .collect();
            for id in dropped {
                self.settle(
                    &id,
                    Err((vendetta_kit::requests::DROPPED.into(), true, None)),
                );
            }
            for (_, ToolAsk { topic, key, .. }) in self.tool_detail_requests.drain() {
                if let Some(ui) = self.chats.get_mut(&topic)
                    && matches!(
                        ui.view.tool_details.get(&key),
                        Some(ToolDetailState::Loading)
                    )
                {
                    ui.view.tool_details.remove(&key);
                    ui.view
                        .unfolded
                        .retain(|id| super::transcript::tool_part_key(id) != Some(key.as_str()));
                    if self.open.as_deref() == Some(topic.as_str()) {
                        changed.open = true;
                    }
                }
            }
        }
        if link == Link::Online && self.link != Link::Online {
            self.link = link;
            self.ask_again();
            self.send_waiting();
            // Agents may have changed while away: each chat asks again.
            self.commands.clear();
            self.people.clear();
            for info in self.infos.values_mut() {
                info.moment = None;
            }
            self.tasks_asked = false;
            if let Some(open) = self.open.clone() {
                self.ask_commands(&open);
            }
            return changed;
        }
        if let Link::Refused { message, .. } = &link {
            self.toast = Some((message.clone(), true));
        }
        self.link = link;
        changed
    }

    /// The owner leaves this server for another. Its messages stay, for when
    /// they are back; a stop would come too late then, so it is not asked again.
    pub(crate) fn leave(&mut self) {
        self.link_changed(Link::Connecting);
        let asked: Vec<String> = self.requests.keys().cloned().collect();
        for id in asked {
            self.settle(
                &id,
                Err((vendetta_kit::requests::DROPPED.into(), true, None)),
            );
        }
        self.outbox.clear();
        self.moving.clear();
        self.move_checked.clear();
        self.move_replies.clear();
    }

    /// The owner is back, over a new link.
    pub(crate) fn back_on(&mut self, resume: Arc<Mutex<Resume>>) {
        self.resume = Some(resume);
    }

    /// Stops and interrupts the last connection wrote and heard nothing of go again once, under the
    /// same IDs.
    fn ask_again(&mut self) {
        for request in self.requests.values_mut() {
            if let Some((frame, sent)) = &mut request.again
                && !*sent
            {
                *sent = true;
                self.outbox.push(frame.clone());
            }
        }
    }

    /// Where the next `hello` resumes.
    fn keep_resume(&self) {
        let Some(resume) = &self.resume else {
            return;
        };
        let Ok(mut resume) = resume.lock() else {
            return;
        };
        resume.epoch.clone_from(&self.chat.state.epoch);
        resume.seq = self.chat.state.seq;
    }

    fn frame(&mut self, frame: &Value) -> Changed {
        if frame["type"] == "reply_text" {
            self.chat.apply(frame);
            let changes = self.chat.take_changes();
            let open = self
                .open
                .as_deref()
                .is_some_and(|open| changes.messages.contains_key(open));
            return Changed {
                open,
                ..Changed::default()
            };
        }
        // The plugins' contributions and their actions' replies are the
        // app's, not the chat engine's.
        if matches!(frame["type"].as_str(), Some("ui" | "ui_action_result")) {
            return self.plugin_frame(frame);
        }
        let events: Vec<&Value> = if frame["type"] == "events" {
            frame["events"]
                .as_array()
                .map(|list| list.iter().collect())
                .unwrap_or_default()
        } else {
            vec![frame]
        };
        // Named before the engine drops it.
        for event in events.iter().filter(|e| e["type"] == "topic_deleted") {
            if let Some(id) = event["topic"].as_str() {
                self.moving.remove(id);
                self.move_checked.remove(id);
                if let Some(topic) = self.chat.state.topics.get(id) {
                    self.deleted.push(super::ChatName::of(topic));
                    if topic.group_chat.is_some() {
                        // A deleted group's id makes none again.
                        self.group_ids.clear();
                    }
                }
            }
        }
        let lost = self.going_to_deleted(&events);
        let effects = vendetta_kit::passed::expand(self.chat.apply(frame), frame);
        let mut changed = self.changes();
        self.forget_gone(lost);
        for effect in effects {
            changed.merge(self.effect(effect, frame, &events));
        }
        // Not every event reaches the engine's effects: upload statuses come as they are.
        for event in &events {
            let mut recheck_move = false;
            if matches!(event["type"].as_str(), Some("snapshot" | "welcome")) {
                self.self_worker = event["self_worker"].as_str().map(str::to_owned);
                self.move_unsupported = false;
                self.move_checked.clear();
                recheck_move = true;
            }
            if matches!(
                event["type"].as_str(),
                Some("snapshot" | "welcome" | "workers")
            ) && let Some(workers) = event["workers"].as_array().filter(|w| !w.is_empty())
            {
                // An empty list keeps the one known, as the kit's endpoints do.
                let workers: Vec<_> = workers
                    .iter()
                    .filter_map(|worker| serde_json::from_value(worker.clone()).ok())
                    .collect();
                if workers != self.workers {
                    self.log.book.refresh();
                    changed.log = true;
                }
                self.workers = workers;
                changed.list = true;
                changed.open = true;
                recheck_move = true;
            }
            if recheck_move && let Some(open) = self.open.clone() {
                self.check_moving_once(&open);
            }
            if frame["type"] == "events"
                && matches!(event["type"].as_str(), Some("ui" | "ui_action_result"))
            {
                changed.merge(self.plugin_frame(event));
            }
            if event["type"] == "log" {
                self.log.book.told(event["worker"].as_str());
            }
            if event["type"] == "upload_status" {
                changed.merge(self.upload_status(event));
            }
        }
        if frame["type"] == "snapshot" {
            self.take_waiting();
        }
        self.let_go_arrived();
        self.tell_unlisted();
        self.send_waiting();
        self.ask_newest();
        self.keep_resume();
        changed
    }

    /// What the engine says changed, as the view redraws it.
    fn changes(&mut self) -> Changed {
        let changes = self.chat.take_changes();
        if changes.is_empty() {
            return Changed::default();
        }
        let open = self.open.as_deref();
        let open_changed = open.is_some_and(|open| {
            changes.topics.contains(open) || changes.messages.contains_key(open)
        }) || changes.queues
            || changes.progress
            || self.shows_card_of(&|own| {
                changes.topics.contains(own) || changes.messages.contains_key(own)
            });
        Changed {
            // Titles, states, unread counts, and activity all show in the list.
            list: !changes.topics.is_empty() || changes.groups || !changes.messages.is_empty(),
            open: open_changed,
            ..Changed::default()
        }
    }

    fn effect(&mut self, effect: Effect, frame: &Value, events: &[&Value]) -> Changed {
        let passed = |index: Option<usize>| match index {
            Some(index) => events.get(index).copied().unwrap_or(&Value::Null),
            None => frame,
        };
        match effect {
            // Kept until it is seen to have arrived ([`Self::let_go_arrived`]).
            Effect::Sent { .. } => {}
            Effect::SendFailed { client_id, message } => {
                if self.chat.find_send(&client_id).is_none() {
                    // Forgotten with its chat, and said then with its words.
                    return Changed::default();
                }
                self.toast = Some((message, true));
            }
            Effect::SendAgain { topic, after_ms } => {
                let due = Instant::now() + Duration::from_millis(after_ms.into());
                self.resting.entry(topic).or_insert(due);
            }
            Effect::GetMessage { topic, id } => {
                self.outbox
                    .push(json!({"type": "get_message", "topic": topic, "id": id}));
            }
            Effect::Older { topic, before } => {
                let request = self.next_id("older");
                self.outbox.push(json!({"type": "older", "request": request, "topic": topic, "before": before, "limit": 50}));
            }
            Effect::Resynced => {
                return Changed {
                    list: true,
                    open: true,
                    ..Changed::default()
                };
            }
            Effect::Toast { text, warning } => self.toast = Some((text, warning)),
            Effect::Rejected { message, .. } => self.toast = Some((message, true)),
            // Tasks are only offered: a hub that can't list them leaves the @ menu its agents.
            Effect::RequestFailed { request, .. } if request == "tasks" => {}
            Effect::RequestFailed { message, .. } => self.toast = Some((message, true)),
            Effect::Tasks(index) => self.tasks_pushed(passed(index)),
            Effect::Blob { id, data, .. } => self.fetched(&id, &data),
            Effect::Result(result) => return self.result(result),
            Effect::Pass(_)
            | Effect::Connected
            | Effect::Paired { .. }
            | Effect::Incoming { .. }
            | Effect::Alerted { .. }
            | Effect::Unshared { .. }
            | Effect::ProjectFiles(_)
            | Effect::NarrationPart { .. }
            | Effect::PushRegistered
            | Effect::WebPushRegistered
            | Effect::WebPushUnregistered
            | Effect::Projects => {}
        }
        Changed::default()
    }

    /// The reply to a request: one of `requests`, a `media` link, or a refused fetch.
    fn result(&mut self, result: RequestResult) -> Changed {
        let RequestResult {
            request,
            ok,
            message,
            uncertain,
            busy,
            reason,
            value,
        } = result;
        let message = message.unwrap_or_else(|| "Vendetta refused it".to_owned());
        if let Some(changed) =
            self.log_answered(&request, if ok { Ok(&value) } else { Err(&message) })
        {
            return changed;
        }
        if self.tool_detail_requests.contains_key(&request) {
            return self.tool_detail_settled(&request, ok.then_some(&value), busy);
        }
        if self.opening_media.remove(&request) {
            self.media_result(if ok { Ok(value) } else { Err(message) });
            return Changed::default();
        }
        let Some(pending) = self.requests.get(&request) else {
            if !ok && !self.fetch_refused(&request, &message) {
                self.toast = Some((message, true));
            }
            return Changed::default();
        };
        let outcome = if !ok {
            Err((message, uncertain, reason))
        } else if matches!(pending.kind, Pending::Queue(_) | Pending::AfterTurn(..)) {
            // A queue change answers whole.
            if value["ok"] == false {
                Err((failure(&value), false, None))
            } else {
                Ok(Value::Null)
            }
        } else {
            Ok(value)
        };
        self.settle(&request, outcome)
    }

    /// The pushed task list, open tasks only, for the @ menu.
    fn tasks_pushed(&mut self, frame: &Value) {
        self.tasks = frame["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|task| !matches!(task["status"].as_str(), Some("done" | "canceled")))
            .filter_map(|task| {
                let id = task["id"].as_str()?.to_owned();
                let title = task["title"].as_str()?.to_owned();
                let project = task["project_ids"][0]
                    .as_str()
                    .unwrap_or("Personal")
                    .to_owned();
                Some((id, title, project))
            })
            .collect();
    }

    /// A plugin frame, the app's own: the contributions, or an action's reply.
    fn plugin_frame(&mut self, frame: &Value) -> Changed {
        match frame["type"].as_str().unwrap_or_default() {
            "ui" => {
                self.contributions = frame["contributions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
            "ui_action_result" => {
                let Some(id) = frame["request"].as_str().map(str::to_owned) else {
                    return Changed::default();
                };
                let outcome = if frame["ok"] == false {
                    Err((failure(frame), false, None))
                } else {
                    Ok(frame.clone())
                };
                return self.settle(&id, outcome);
            }
            _ => {}
        }
        Changed::default()
    }

    /// A request's answer: its value, or why not and whether it may have
    /// happened anyway.
    fn settle(
        &mut self,
        id: &str,
        outcome: Result<Value, (String, bool, Option<String>)>,
    ) -> Changed {
        let Some(request) = self.requests.remove(id) else {
            return Changed::default();
        };
        // What an agent runs on shows on the message box and in its own view, in no message.
        let figures = matches!(request.kind, Pending::Info(_) | Pending::Jobs(..));
        let changed = Changed {
            open: !figures,
            link: figures,
            ..Changed::default()
        };
        if let Pending::Agent(topic, action, subject, args) = &request.kind {
            let outcome = match &outcome {
                Ok(value) => Ok(value),
                Err((message, uncertain, _)) => Err((message.as_str(), *uncertain)),
            };
            self.agent_settled(topic, action, subject.clone(), args, outcome);
            return changed;
        }
        let mut changed = changed;
        match (&request.kind, outcome) {
            (Pending::NewGroup(id), outcome) => {
                if outcome.is_ok() {
                    self.group_ids.retain(|_, it| it != id);
                }
                let made = outcome.map_err(|(message, ..)| message);
                self.made_groups.push(made.and_then(|value| {
                    let topic = value["topic"].as_str().map(str::to_owned);
                    topic.ok_or_else(|| "Vendetta's answer could not be read.".to_owned())
                }));
            }
            (Pending::Invites, outcome) => {
                let read = outcome.map_err(|(message, ..)| message);
                self.invites = Some(read.and_then(|value| {
                    serde_json::from_value::<vendetta_app_wire::GroupPeople>(value)
                        .map(|answer| answer.people)
                        .map_err(|_| "Vendetta's answer could not be read.".to_owned())
                }));
            }
            (Pending::Commands(topic), Ok(value)) => {
                let list = value["commands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|command| {
                        let name = command["name"].as_str()?.trim().trim_start_matches('/');
                        (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| {
                            (
                                name.to_owned(),
                                command["description"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .trim()
                                    .to_owned(),
                            )
                        })
                    })
                    .fold(Vec::<(String, String)>::new(), |mut list, command| {
                        if !list.iter().any(|(name, _)| *name == command.0) {
                            list.push(command);
                        }
                        list
                    });
                self.commands.insert(topic.clone(), list);
            }
            // A read: no commands, no toast; the next open asks again.
            (Pending::Commands(_), Err(_)) => {}
            // Its computer is off: the chat stays, and says so itself.
            (Pending::Delete(topic), Ok(value)) if value["waits"] == true => {
                let chat = self.topic(topic);
                let waits = vendetta_kit::launch::WaitingChat {
                    title: chat.map(|chat| chat.title.clone()).unwrap_or_default(),
                    computer: value["computer"].as_str().map(str::to_owned),
                    kept: chat.is_some_and(|chat| chat.kept),
                };
                let said = vendetta_kit::launch::deletion_outcome(&[], &[waits], &[]);
                self.toast = Some((said.text, false));
                changed.list = true;
            }
            (Pending::Delete(topic), Ok(value)) => {
                // Why what it was doing goes on without it.
                self.toast = Some(match value["continues"].as_str() {
                    Some(why) => (format!("Deleted. {why}"), true),
                    None => ("Deleted".into(), false),
                });
                if self.open.as_deref() == Some(topic) {
                    self.open = None;
                }
                changed.list = true;
            }
            (Pending::Stop(_) | Pending::ForceStop(_), Ok(value)) => {
                if let Some(why) = value["continues"].as_str() {
                    self.toast = Some((why.to_owned(), true));
                } else if value["stopping"] == true {
                    self.toast = Some(("Stopping".into(), false));
                }
            }
            (Pending::Rename(_) | Pending::Interrupt(_) | Pending::Queue(_), Ok(_))
            | (Pending::AfterTurn(..), Ok(_)) => {}
            (Pending::AfterTurn(topic, text), Err((message, _, _))) => {
                self.toast = Some((message, true));
                self.returned.push((topic.clone(), text.clone()));
            }
            (Pending::People(topic), Ok(value)) => {
                let people = value["people"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|person| {
                        let name = person["name"].as_str().filter(|n| !n.is_empty())?;
                        let shown = person["display_name"].as_str().filter(|n| !n.is_empty())?;
                        Some((name.to_owned(), shown.to_owned()))
                    })
                    .collect();
                self.people.insert(topic.clone(), people);
            }
            // A read: no one to name; the next connection asks again.
            (Pending::People(topic), Err(_)) => {
                self.people.insert(topic.clone(), Vec::new());
            }
            (Pending::Note(topic), Ok(_)) => self.notes_sent.push(topic.clone()),
            (Pending::Plugin(_, plugin), Ok(result)) => {
                if let Some(notice) = result["notice"].as_str().filter(|n| !n.is_empty()) {
                    self.toast = Some((notice.to_owned(), false));
                }
                // A page it asks to show opens on the Overview.
                if let Some(page) = result["on"]["page"].as_str() {
                    self.follow = Some((plugin.clone(), page.to_owned()));
                }
            }
            (Pending::Info(topic), Ok(value)) => {
                let entry = self.infos.entry(topic.clone()).or_default();
                match super::usage::parse(&value) {
                    Some(info) => {
                        entry.read = Some((info, super::now_ms()));
                        entry.error = None;
                    }
                    None => {
                        entry.error = Some("The server sent usage this client cannot read".into())
                    }
                }
            }
            // A read: the view says why, never a toast.
            (Pending::Info(topic), Err((message, _, _))) => {
                self.infos.entry(topic.clone()).or_default().error = Some(message);
            }
            // A read: the dialog says why, never a toast.
            (Pending::Jobs(topic, job), outcome) => self.jobs_answers.push(JobsAnswer {
                topic: topic.clone(),
                job: job.clone(),
                answer: outcome
                    .map_err(|(message, _, _)| message)
                    .and_then(|frame| {
                        let jobs = frame["jobs"].to_string();
                        vendetta_kit::agent_jobs::answer(Some(&jobs), None)
                    }),
            }),
            (Pending::Choice(topic, provider), Ok(value)) => {
                self.toast = Some(match super::usage::summary(&value, provider) {
                    Some(text) => (text, false),
                    None => (
                        "The server's answer could not be read; the model may have changed.".into(),
                        true,
                    ),
                });
                // The figures as it runs now.
                let topic = topic.clone();
                self.read_info(&topic);
            }
            (
                Pending::Move {
                    topic,
                    attempt,
                    to,
                    from,
                },
                Ok(value),
            ) => {
                let state = value["state"].as_str();
                let computer = value["computer"]
                    .as_str()
                    .or(to.as_deref())
                    .unwrap_or_default()
                    .to_owned();
                let waiting = value["waiting"].as_str().map(str::to_owned);
                let trouble = value["trouble"].as_str().map(str::to_owned);
                let prev_from = self.moving.get(topic).and_then(|m| m.from.clone());
                if matches!(state, Some("moving" | "waiting")) {
                    let clean_from = from.clone().or(prev_from).filter(|f| f != &computer);
                    self.moving.insert(
                        topic.clone(),
                        super::chat_move::MovingChat {
                            to: computer,
                            from: clean_from,
                            state: state.map(str::to_owned),
                            waiting,
                            trouble,
                            next_poll_ms: super::now_ms()
                                + vendetta_kit::chat_move::MOVE_POLL_MS as i64,
                        },
                    );
                } else {
                    self.moving.remove(topic);
                }
                self.move_replies.push(super::chat_move::MoveReply::Moved {
                    topic: topic.clone(),
                    attempt: *attempt,
                    ok: true,
                    uncertain: false,
                    reason: None,
                    message: String::new(),
                });
            }
            (
                Pending::Move {
                    topic, attempt, to, ..
                },
                Err((message, uncertain, reason)),
            ) => {
                if message == "Unsupported agent action" {
                    self.move_unsupported = true;
                }
                if !self.move_unsupported
                    && let Some(moving) = self.moving.get_mut(topic)
                {
                    moving.next_poll_ms =
                        super::now_ms() + vendetta_kit::chat_move::MOVE_POLL_MS as i64;
                }
                if to.is_some() {
                    self.move_replies.push(super::chat_move::MoveReply::Moved {
                        topic: topic.clone(),
                        attempt: *attempt,
                        ok: false,
                        uncertain,
                        reason,
                        message,
                    });
                }
            }
            (Pending::MoveProjects { topic, attempt }, Ok(value)) => {
                let list = value["projects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| {
                        let id = p["id"].as_str()?.to_owned();
                        let name = p["name"].as_str()?.to_owned();
                        Some((id, name))
                    })
                    .collect();
                self.move_replies
                    .push(super::chat_move::MoveReply::Projects {
                        topic: topic.clone(),
                        attempt: *attempt,
                        result: Ok(list),
                    });
            }
            (Pending::MoveProjects { topic, attempt }, Err((message, _, _))) => {
                self.move_replies
                    .push(super::chat_move::MoveReply::Projects {
                        topic: topic.clone(),
                        attempt: *attempt,
                        result: Err(message),
                    });
            }
            (Pending::Agent(..), _) => unreachable!("settled above"),
            (_, Err((message, false, _))) => self.toast = Some((message, true)),
            (_, Err((message, true, _))) => {
                self.toast = Some((
                    format!("{message} It may have happened; check the chat before trying again."),
                    true,
                ))
            }
        }
        changed
    }

    // MARK: Requests

    fn request(&mut self, kind: Pending, mut frame: Value, again: bool) {
        if !self.online() {
            let offline = "Offline. Nothing was sent.".to_owned();
            match kind {
                Pending::Move {
                    topic,
                    attempt,
                    to: Some(_),
                    ..
                } => {
                    self.move_replies.push(super::chat_move::MoveReply::Moved {
                        topic,
                        attempt,
                        ok: false,
                        uncertain: false,
                        reason: None,
                        message: offline,
                    });
                }
                Pending::MoveProjects { topic, attempt } => {
                    self.move_replies
                        .push(super::chat_move::MoveReply::Projects {
                            topic,
                            attempt,
                            result: Err(offline),
                        });
                }
                Pending::NewGroup(_) => self.made_groups.push(Err(offline)),
                Pending::Invites => self.invites = Some(Err(offline)),
                _ => self.toast = Some((offline, true)),
            }
            return;
        }
        let id = self.next_id("req");
        frame["request"] = json!(id);
        self.outbox.push(frame.clone());
        self.requests.insert(
            id,
            Request {
                kind,
                again: again.then_some((frame, false)),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn queue(&mut self, topic: &str, text: &str) {
        self.queue_naming(topic, text, &[]);
    }

    /// Whether the owner pinned the chat's agent.
    pub(crate) fn pinned(&self, topic: &str) -> bool {
        self.chat.state.pinned.agents.iter().any(|id| id == topic)
    }

    /// Reorders sibling chats manually, persisted on the worker/coordinator and synced to all apps.
    pub(crate) fn reorder_agents(&mut self, topics: Vec<String>) {
        if topics.is_empty() || !self.online() {
            return;
        }
        // Shown moved at once; the server's moved list follows before the reply.
        let moving: Vec<&str> = topics.iter().map(String::as_str).collect();
        self.chat.state.list = vendetta_kit::chat_list::moved(&self.chat.state.list, &moving);
        let id = self.next_id("req");
        self.outbox.push(json!({
            "type": "agents",
            "action": "reorder",
            "request": id,
            "args": { "topics": topics },
        }));
    }

    /// Adds a message to the chat's queue, for after the agent's turn; `mentions` are the agents and
    /// tasks it names with @.
    pub(crate) fn queue_naming(&mut self, topic: &str, text: &str, mentions: &[(&str, String)]) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let mut frame = json!({"type": "queue", "topic": topic, "action": "add", "text": text});
        if !mentions.is_empty() {
            frame["mentions"] = mention_refs(mentions);
        }
        let kind = Pending::AfterTurn(topic.to_owned(), text.to_owned());
        self.request(kind, frame, true);
    }

    /// Asks once a connection for the open tasks the @ menu offers.
    pub(crate) fn ask_tasks(&mut self) {
        if self.tasks_asked || !self.online() {
            return;
        }
        self.tasks_asked = true;
        self.outbox.push(json!({"type": "tasks"}));
    }

    /// Edits, moves, removes, clears, or resumes a chat's queue, as the apps' queue dialog.
    pub(crate) fn change_queue(&mut self, topic: &str, action: &str, fields: Value) {
        let mut frame = json!({"type": "queue", "topic": topic, "action": action});
        if let (Some(frame), Some(fields)) = (frame.as_object_mut(), fields.as_object()) {
            frame.extend(fields.clone());
        }
        self.request(Pending::Queue(topic.to_owned()), frame, false);
    }

    /// A button on a message: a card's choice, Send now (`n:now`), or Cancel (`n:cancel`).
    pub(crate) fn press(&mut self, topic: Option<&str>, message: &str, data: &str) {
        self.press_with(topic, message, data, None);
    }

    /// A button on a message, optionally carrying the owner's words as `value`.
    pub(crate) fn press_with(
        &mut self,
        topic: Option<&str>,
        message: &str,
        data: &str,
        value: Option<&str>,
    ) {
        if !self.online() {
            self.toast = Some(("Offline. Nothing was sent.".into(), true));
            return;
        }
        let request = self.next_id("press");
        let value = value
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.chars().take(4_000).collect::<String>());
        let mut frame = json!({"type": "press", "topic": topic, "message": message, "data": data, "request": request});
        if let Some(value) = value {
            frame["value"] = json!(value);
        }
        self.outbox.push(frame);
    }

    pub(crate) fn rename(&mut self, topic: &str, name: &str) {
        self.request(
            Pending::Rename(topic.to_owned()),
            json!({"type": "agents", "action": "rename", "args": {"topic": topic, "name": name.trim()}}),
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn move_agent(
        &mut self,
        topic: &str,
        attempt: u64,
        to: Option<String>,
        from: Option<String>,
        knowing: Option<String>,
        project: Option<String>,
        only_moving: bool,
        stop: Option<String>,
    ) {
        let mut args = json!({"topic": topic});
        if let Some(to) = &to {
            args["to"] = json!(to);
        }
        if let Some(knowing) = &knowing {
            args["knowing"] = json!(knowing);
        }
        if let Some(project) = &project {
            args["project"] = json!(project);
        }
        if only_moving {
            args["only_moving"] = json!(true);
        }
        if let Some(stop) = &stop {
            args["stop"] = json!(stop);
        }
        self.request(
            Pending::Move {
                topic: topic.to_owned(),
                attempt,
                to,
                from,
            },
            json!({"type": "agents", "action": "move", "args": args}),
            false,
        );
    }

    pub(crate) fn load_move_projects(&mut self, topic: &str, attempt: u64) {
        self.request(
            Pending::MoveProjects {
                topic: topic.to_owned(),
                attempt,
            },
            json!({"type": "agents", "action": "projects", "args": {}}),
            false,
        );
    }

    pub(crate) fn poll_moves(&mut self, now_ms: i64) {
        if !self.online() {
            return;
        }
        let due: Vec<String> = self
            .moving
            .iter()
            .filter(|(_, m)| now_ms >= m.next_poll_ms)
            .map(|(topic, _)| topic.clone())
            .collect();
        for topic in due {
            if let Some(m) = self.moving.get_mut(&topic) {
                m.next_poll_ms = now_ms + 30_000;
            }
            self.move_agent(&topic, 0, None, None, None, None, false, None);
        }
    }

    pub(crate) fn delete(&mut self, topic: &str) {
        self.request(
            Pending::Delete(topic.to_owned()),
            json!({"type": "agents", "action": "delete", "args": {"topic": topic, "waits": true}}),
            false,
        );
    }

    /// Ends the agent's running turn, as Escape in its terminal: sent again
    /// once when its connection drops unanswered.
    pub(crate) fn interrupt(&mut self, topic: &str) {
        self.request(
            Pending::Interrupt(topic.to_owned()),
            json!({"type": "agents", "action": "interrupt", "args": {"topic": topic}}),
            true,
        );
    }

    /// Reads what a chat's agent's records say of it, unless a read is out.
    pub(crate) fn read_info(&mut self, topic: &str) {
        let asking = Pending::Info(topic.to_owned());
        if self.requests.values().any(|r| r.kind == asking) {
            return;
        }
        let moment = self.topic(topic).map(Moment::of);
        let info = self.infos.entry(topic.to_owned()).or_default();
        info.asked_ms = super::now_ms();
        info.moment = moment;
        self.request(
            asking,
            json!({"type": "agents", "action": "info", "args": {"topic": topic}}),
            false,
        );
    }

    /// Reads a chat's background jobs, or `job` in full, unless that read is out.
    pub(crate) fn read_jobs(&mut self, topic: &str, job: Option<&str>) {
        let asking = Pending::Jobs(topic.to_owned(), job.map(str::to_owned));
        if self.requests.values().any(|r| r.kind == asking) {
            return;
        }
        let mut frame = json!({"type": "agent_jobs", "topic": topic});
        if let Some(job) = job {
            frame["job"] = json!(job);
        }
        self.request(asking, frame, false);
    }

    /// Whether what was read of a chat's agent may be of an earlier [`Moment`].
    pub(crate) fn info_moved(&self, topic: &str) -> bool {
        self.infos
            .get(topic)
            .is_none_or(|info| info.moment != self.topic(topic).map(Moment::of))
    }

    /// Reads what the open chat's message box says of its agent, once for each [`Moment`], and
    /// while its turn runs `on_screen` every [`super::usage::FIGURE_MS`].
    pub(crate) fn keep_info(&mut self, on_screen: bool) {
        let Some(open) = self.open.clone().filter(|_| self.online()) else {
            return;
        };
        let shows = self.topic(&open).is_some_and(|topic| {
            let is_agents = topic.start.is_none() && topic.group_chat.is_none();
            is_agents && self.read_only(topic).is_none()
        });
        let runs = on_screen
            && (self.topic(&open)).is_some_and(|topic| topic.state == AgentState::Running);
        let due = runs
            && self.infos.get(&open).is_some_and(|info| {
                super::now_ms() - info.asked_ms >= super::usage::FIGURE_MS
                    && info
                        .read
                        .as_ref()
                        .is_none_or(|(read, _)| read.may_tell_figure())
            });
        if shows && (due || self.info_moved(&open)) {
            self.read_info(&open);
        }
    }

    /// Moves a chat's running agent to another model or effort, sending only
    /// the part chosen; never sent again.
    pub(crate) fn set_choice(&mut self, topic: &str, provider: &str, model: &str, effort: &str) {
        let mut args = json!({"topic": topic});
        if !model.trim().is_empty() {
            args["model"] = json!(model.trim());
        }
        if !effort.is_empty() {
            args["effort"] = json!(effort);
        }
        self.request(
            Pending::Choice(topic.to_owned(), provider.to_owned()),
            json!({"type": "agents", "action": "set_choice", "args": args}),
            false,
        );
    }

    /// One of the chat menu's agent actions, as the apps send it; its toast
    /// names `subject` in the kit's words.
    pub(crate) fn agent_action(
        &mut self,
        topic: &str,
        action: &str,
        args: Value,
        subject: ToastSubject,
    ) {
        self.request(
            Pending::Agent(topic.to_owned(), action.to_owned(), subject, args.clone()),
            json!({"type": "agents", "action": action, "args": args}),
            false,
        );
    }

    /// Whether this very action is on its way.
    pub(super) fn asked_agent(&self, topic: &str, action: &str, args: &Value) -> bool {
        let is_it = |request: &Request| matches!(&request.kind, Pending::Agent(t, a, _, with) if t == topic && a == action && with == args);
        self.requests.values().any(is_it)
    }

    /// Makes the group `id` of `agents`, each `{topic, name}`: asked again it is the same one.
    pub(super) fn make_group(&mut self, id: &str, title: &str, agents: Vec<Value>) {
        let args = json!({"group": id, "title": title, "agents": agents});
        self.request(
            Pending::NewGroup(id.to_owned()),
            json!({"type": "agents", "action": "group_create", "args": args}),
            false,
        );
    }

    pub(super) fn read_invites(&mut self, topic: &str) {
        let args = json!({"topic": topic});
        self.request(
            Pending::Invites,
            json!({"type": "agents", "action": "group_people", "args": args}),
            false,
        );
    }

    /// Whether a new group is on its way.
    pub(super) fn makes_group(&self) -> bool {
        self.requests
            .values()
            .any(|r| matches!(r.kind, Pending::NewGroup(_)))
    }

    /// An agent action's answer, toasted in the kit's words, as the apps do.
    fn agent_settled(
        &mut self,
        topic: &str,
        action: &str,
        mut subject: ToastSubject,
        args: &Value,
        outcome: Result<&Value, (&str, bool)>,
    ) {
        use vendetta_kit::agent_toasts::{Outcome, agent_toast};
        let (said, message) = match outcome {
            Ok(value) => {
                // A team change's answer when a manager was not told: why.
                if value["notified"] == false {
                    subject.unnotified = Some(
                        value["notice_error"]
                            .as_str()
                            .unwrap_or("it did not take the message")
                            .to_owned(),
                    );
                }
                if action == "release"
                    && value["dismissed"].as_array().is_some_and(|d| !d.is_empty())
                {
                    subject.detail = "dismissed".into();
                }
                if action == "restart" {
                    subject.headless = args["headless"].as_bool();
                    if let Some(why) = value["continues"].as_str() {
                        subject.detail = why.to_owned();
                    }
                }
                (Outcome::Done, "")
            }
            Err((message, _))
                if action == "restart"
                    && args["force"] != true
                    && vendetta_kit::restart::offers_force(message) =>
            {
                self.force_restart = Some((topic.to_owned(), subject, args.clone()));
                return;
            }
            Err((message, true)) => (Outcome::Uncertain, message),
            Err((message, false)) => (Outcome::Failed, message),
        };
        self.toast = match agent_toast(action, said, message, &subject) {
            Some(toast) => Some((toast.text, toast.tone != "done")),
            // A declared agent's start: the file's, which the kit leaves to each app.
            None if action == "start_declared" && said == Outcome::Done => {
                Some((format!("Starting {}", subject.name), false))
            }
            None => return,
        };
    }

    /// What is on its way to a chat, as its row and menu show it.
    pub(crate) fn busy(&self, topic: &str) -> Busy {
        let mut busy = Busy::default();
        for request in self.requests.values() {
            match &request.kind {
                Pending::Delete(t) if t == topic => busy.deleting = true,
                Pending::Stop(t) if t == topic => busy.stopping = true,
                Pending::ForceStop(t) if t == topic => busy.force_stopping = true,
                Pending::Interrupt(t) if t == topic => busy.interrupting = true,
                Pending::Rename(t) if t == topic => busy.renaming = true,
                Pending::Agent(t, action, ..) if t == topic => match action.as_str() {
                    "restart" => busy.restarting = true,
                    "mute" => busy.muting = true,
                    "keep" => busy.keeping = true,
                    _ => {}
                },
                _ => {}
            }
        }
        busy
    }

    /// The chat menu's actions on their way to the chat, chosen again only
    /// once answered (`chat_menu::Context::pending`).
    pub(crate) fn pending_actions(&self, topic: &str) -> Vec<String> {
        let mut pending: Vec<String> = Vec::new();
        for request in self.requests.values() {
            let action = match &request.kind {
                Pending::Delete(t) if t == topic => "delete",
                Pending::Stop(t) | Pending::ForceStop(t) if t == topic => "stop",
                Pending::Interrupt(t) if t == topic => "interrupt",
                Pending::Move {
                    topic: t,
                    to: Some(_),
                    ..
                } if t == topic && self.moving.contains_key(topic) => "giveUpMove",
                Pending::Agent(t, action, ..) if t == topic => match action.as_str() {
                    "start_declared" => "start",
                    "set_team_updates" => "teamUpdates",
                    "take_back_deletion" => "takeBack",
                    action => action,
                },
                _ => continue,
            };
            if !pending.iter().any(|p| p == action) {
                pending.push(action.to_owned());
            }
        }
        pending
    }

    /// A plugin's `chat_menu` item, for this chat.
    pub(crate) fn plugin_action(&mut self, topic: &str, plugin: &str, node: &str) {
        self.request(
            Pending::Plugin(topic.to_owned(), plugin.to_owned()),
            json!({"type": "ui_action", "plugin": plugin, "node": node, "context": {"topic": topic}}),
            false,
        );
    }

    /// Stops the chat's agent, or forces the stop a Stop did not finish,
    /// as the kit's stop control says.
    pub(crate) fn stop(&mut self, topic: &str) {
        let stopping = self.topic(topic).and_then(|t| t.stopping_ms);
        let control = vendetta_kit::stop::stop_control(stopping, now_ms());
        match control.action.as_deref() {
            Some("stop") => self.request(
                Pending::Stop(topic.to_owned()),
                json!({"type": "agents", "action": "stop", "args": {"topic": topic}}),
                true,
            ),
            Some("force_stop") => self.request(
                Pending::ForceStop(topic.to_owned()),
                json!({"type": "agents", "action": "force_stop", "args": {"topic": topic}}),
                false,
            ),
            _ => self.toast = Some((control.label, false)),
        }
    }

    /// Asks for a shared chat's other people, once each time it opens.
    pub(crate) fn ask_people(&mut self, topic: &str) {
        let shared = self
            .topic(topic)
            .is_some_and(|t| t.shared.is_some() || !t.shares.is_empty());
        let asking = self
            .requests
            .values()
            .any(|r| r.kind == Pending::People(topic.to_owned()));
        if !shared || asking || self.people.contains_key(topic) || !self.online() {
            return;
        }
        let request = self.next_id("req");
        self.outbox.push(json!({"type": "notes", "action": "people", "args": {"topic": topic}, "request": request}));
        self.requests.insert(
            request,
            Request {
                kind: Pending::People(topic.to_owned()),
                again: None,
            },
        );
    }

    /// Writes a note to a shared chat's people, naming them by `name`: never
    /// to its agent.
    pub(crate) fn note(&mut self, topic: &str, text: &str, people: &[String]) {
        self.request(
            Pending::Note(topic.to_owned()),
            json!({"type": "notes", "action": "add", "args": {"topic": topic, "text": text.trim(), "mentions": people}}),
            false,
        );
    }

    /// Whether a note to the chat is on its way.
    pub(crate) fn noting(&self, topic: &str) -> bool {
        self.requests
            .values()
            .any(|r| r.kind == Pending::Note(topic.to_owned()))
    }

    /// Whether a chat's slash commands are on their way.
    pub(crate) fn commands_loading(&self, topic: &str) -> bool {
        self.requests
            .values()
            .any(|r| r.kind == Pending::Commands(topic.to_owned()))
    }

    /// Asks for a chat's slash commands, unless they are here or on their way.
    pub(crate) fn ask_commands(&mut self, topic: &str) {
        let asking = self
            .requests
            .values()
            .any(|r| r.kind == Pending::Commands(topic.to_owned()));
        let is_group = self.topic(topic).is_some_and(|it| it.group_chat.is_some());
        if asking || is_group || self.commands.contains_key(topic) || !self.online() {
            return;
        }
        let request = self.next_id("req");
        self.outbox.push(json!({"type": "agents", "action": "commands", "args": {"topic": topic}, "request": request}));
        self.requests.insert(
            request,
            Request {
                kind: Pending::Commands(topic.to_owned()),
                again: None,
            },
        );
    }

    // MARK: Reading

    /// Opens a chat, read once the owner sees it (`ChatView::look`), and asks
    /// for its commands.
    pub(crate) fn open_chat(&mut self, topic: &str) {
        if let Some(previous) = self.open.clone().filter(|prev| prev != topic) {
            self.clear_tool_details(&previous);
        }
        // Whole turns may have run while another chat was open.
        if self.open.as_deref() != Some(topic)
            && let Some(info) = self.infos.get_mut(topic)
        {
            info.moment = None;
        }
        self.open = Some(topic.to_owned());
        self.opened = true;
        self.ui(topic);
        self.ask_commands(topic);
        // Who shares it may have changed since: asked again once named.
        self.people.remove(topic);
        self.ask_newest();
        self.check_moving_once(topic);
    }

    /// Asks once when a movable chat opens (or reconnects) whether a move is already under way.
    fn check_moving_once(&mut self, topic_id: &str) {
        if !self.online()
            || self.move_unsupported
            || self.moving.contains_key(topic_id)
            || self.move_checked.contains(topic_id)
        {
            return;
        }
        let Some(topic) = self.topic(topic_id).cloned() else {
            return;
        };
        if !self.can_move(&topic) {
            return;
        }
        self.move_checked.insert(topic_id.to_owned());
        let from = vendetta_kit::chat_move::current_computer(
            &self.workers,
            topic.worker.as_ref().map(|w| w.id.as_str()),
            topic.worker.as_ref().map(|w| w.name.as_str()),
            self.self_worker.as_deref(),
        );
        self.move_agent(topic_id, 0, None, from, None, None, false, None);
    }

    /// Drops in-memory fetched tool details for `topic` and collapses its
    /// expanded tool rows, so tool details live in memory only for the open chat.
    pub(crate) fn clear_tool_details(&mut self, topic: &str) {
        if let Some(ui) = self.chats.get_mut(topic) {
            ui.view.tool_details.clear();
            ui.view
                .unfolded
                .retain(|id| !id.starts_with(super::transcript::TOOL_PREFIX));
        }
        self.tool_detail_requests
            .retain(|_, ask| ask.topic != topic);
    }

    /// Fetches a tool call's full input and capped output on demand when expanded.
    /// Reuses a cached completed/unavailable reply in memory for the open chat,
    /// and refreshes a `running` call when re-expanded.
    pub(crate) fn request_tool_detail(&mut self, topic: &str, key: &str) {
        match self.ui(topic).view.tool_details.get(key) {
            Some(ToolDetailState::Loading) | Some(ToolDetailState::Unavailable) => return,
            Some(ToolDetailState::Loaded(detail)) if detail.status != ToolStatus::Running => {
                return;
            }
            Some(ToolDetailState::Loaded(_)) | None => {}
        }
        if !self.online() {
            self.ui(topic)
                .view
                .tool_details
                .insert(key.to_owned(), ToolDetailState::Unavailable);
            return;
        }
        self.ui(topic)
            .view
            .tool_details
            .insert(key.to_owned(), ToolDetailState::Loading);
        let request = self.next_id("tool-detail");
        self.tool_detail_requests.insert(
            request.clone(),
            ToolAsk {
                topic: topic.to_owned(),
                key: key.to_owned(),
                tries: 0,
                due: None,
            },
        );
        let mut frame = json!({
            "type": "tool_detail",
            "request": request,
            "key": key,
        });
        if !topic.is_empty() {
            frame["topic"] = json!(topic);
        }
        self.outbox.push(frame);
    }

    /// A `tool_detail` request's reply, `answer` its frame, none for a refusal. One
    /// refused as busy ran nothing and goes again after the kit's pauses
    /// (`poll`); any other refusal, or the pauses spent, leaves the call
    /// unavailable instead of loading for good.
    fn tool_detail_settled(
        &mut self,
        request: &str,
        answer: Option<&Value>,
        busy: bool,
    ) -> Changed {
        if answer.is_none()
            && busy
            && let Some(ask) = self.tool_detail_requests.get_mut(request)
            && let Some(pause) = vendetta_kit::requests::busy_pause(ask.tries)
        {
            ask.tries += 1;
            ask.due = Some(
                std::time::Instant::now() + std::time::Duration::from_millis(pause.max(0) as u64),
            );
            return Changed::default();
        }
        let Some(ToolAsk { topic, key, .. }) = self.tool_detail_requests.remove(request) else {
            return Changed::default();
        };
        if self.open.as_deref() != Some(topic.as_str()) {
            return Changed::default();
        }
        let detail = answer
            .and_then(|frame| serde_json::from_value::<ToolDetailResult>(frame.clone()).ok())
            .and_then(|reply| reply.detail);
        let state = match detail {
            Some(detail) => ToolDetailState::Loaded(detail),
            None => ToolDetailState::Unavailable,
        };
        self.ui(&topic).view.tool_details.insert(key, state);
        Changed {
            open: true,
            ..Changed::default()
        }
    }

    /// Tests: every pause over.
    #[cfg(test)]
    pub(crate) fn tool_detail_pauses_over(&mut self) {
        for ask in self.tool_detail_requests.values_mut() {
            if ask.due.is_some() {
                ask.due = Some(std::time::Instant::now());
            }
        }
    }

    /// Asks again the tool calls refused as busy whose pause is over.
    pub(crate) fn ask_busy_tool_details_again(&mut self) {
        let now = std::time::Instant::now();
        let mut again = Vec::new();
        for (request, ask) in &mut self.tool_detail_requests {
            if ask.due.is_some_and(|due| due <= now) {
                ask.due = None;
                let mut frame = json!({"type": "tool_detail", "request": request, "key": ask.key});
                if !ask.topic.is_empty() {
                    frame["topic"] = json!(ask.topic);
                }
                again.push(frame);
            }
        }
        self.outbox.extend(again);
    }

    /// Marks the chat read up to its newest agent message, as the apps do
    /// on opening it and scrolling to its end.
    pub(crate) fn mark_read(&mut self, topic: &str) {
        // One not open, as from the agents' list, is read to its end.
        let all = self.open.as_deref() != Some(topic);
        if let Some(mut mark) = self.read_mark(topic, all)
            && self.online()
        {
            mark["type"] = json!("read");
            self.outbox.push(mark);
        }
    }

    /// What Mark as read on a chat would mark: it and, a manager's, its team
    /// at any depth, wherever they run, those with anything unread.
    pub(crate) fn markable(&self, topic: &str) -> Vec<String> {
        let covers = vendetta_kit::chat_list::read_covers(&self.chat.state.list, &[topic], &[]);
        let covers: Vec<&str> = covers.iter().map(String::as_str).collect();
        self.chat.markable(Some(&covers))
    }

    /// Mark as read from a chat's menu: what `markable` names, in one request.
    pub(crate) fn mark_read_covering(&mut self, topic: &str) {
        let mut reads = Vec::new();
        for topic in self.markable(topic) {
            reads.extend(self.read_mark(&topic, true));
        }
        if !reads.is_empty() && self.online() {
            self.outbox.push(json!({"type": "read", "reads": reads}));
        }
    }

    /// Mark all as read: every chat, in one request.
    pub(crate) fn mark_all_read(&mut self) {
        let topics: Vec<String> = self.chat.state.topics.keys().cloned().collect();
        let mut reads = Vec::new();
        for topic in topics {
            reads.extend(self.read_mark(&topic, true));
        }
        for chunk in reads.chunks(2000) {
            self.outbox.push(json!({"type": "read", "reads": chunk}));
        }
    }

    /// Asks for older messages than those held, as when the owner scrolled
    /// past the top: true when a page is on its way.
    pub(crate) fn load_older(&mut self, topic: &str) -> bool {
        if !self.online() {
            return false;
        }
        if self.chat.log_of(Some(topic)).is_some() {
            return self.older_live(topic);
        }
        let Some(before) = self.chat.load_older(Some(topic)) else {
            return false;
        };
        let request = self.next_id("older");
        self.outbox.push(json!({"type": "older", "request": request, "topic": topic, "before": before, "limit": 50}));
        true
    }

    /// The open chat holds none of its messages and Vendetta has them: asked
    /// for at once, not first when the owner scrolls.
    fn ask_newest(&mut self) {
        if let Some(topic) = self.open.clone()
            && self.chat.log_of(Some(&topic)).is_none()
            && self.chat.list(&topic).is_empty()
        {
            self.load_older(&topic);
        }
    }

    /// Starts a failed start's agent again, in its chat; false when it offers none.
    pub(crate) fn retry_start(&mut self, topic: &str) -> bool {
        let start = self.topic(topic).and_then(|t| t.start.as_ref());
        if !start.is_some_and(|start| start_view(start, now_ms()).retry) {
            return false;
        }
        if !self.pending_actions(topic).iter().any(|a| a == "retry") {
            self.agent_action(
                topic,
                "retry",
                json!({"topic": topic}),
                ToastSubject::default(),
            );
        }
        true
    }

    /// Opens an agent's chat once the app lists it.
    pub(crate) fn want(&mut self, names: super::KeyNames) {
        self.wanted = Some((names, std::time::Instant::now()));
    }

    /// The chat waited for, once the app lists it; it is waited for 30 seconds.
    pub(super) fn take_wanted(&mut self) -> Option<String> {
        let is_late =
            |since: &std::time::Instant| since.elapsed() > std::time::Duration::from_secs(30);
        self.wanted_topic.take_if(|(_, since)| is_late(since));
        let topics = &self.chat.state.topics;
        let made = (self.wanted_topic).take_if(|(topic, _)| topics.contains_key(topic));
        if let Some((topic, _)) = made {
            return Some(topic);
        }
        let (names, since) = self.wanted.as_ref()?;
        let topic = self.topic_of(names);
        if topic.is_some() || is_late(since) {
            self.wanted = None;
        }
        topic
    }

    /// The chat of the agent `names` are of, when the app lists it.
    pub(crate) fn topic_of(&self, names: &super::KeyNames) -> Option<String> {
        let mut topics = self.chat.state.topics.values();
        topics.find(|t| names.is_topic(t)).map(|t| t.id.clone())
    }

    /// Unread messages in a chat, as its row counts them.
    pub(crate) fn unread(&self, topic: &str) -> usize {
        self.chat.unread(Some(topic))
    }

    /// Whether an interrupt of the chat's turn waits for Vendetta's answer.
    pub(crate) fn interrupting(&self, topic: &str) -> bool {
        self.requests
            .values()
            .any(|r| matches!(&r.kind, Pending::Interrupt(t) if t == topic))
    }

    /// A chat's state as shown: none while out of reach.
    pub(crate) fn state_of(&self, topic: &Topic) -> Option<AgentState> {
        self.unreachable(topic).is_none().then_some(topic.state)
    }

    /// What a chat counts as among those that need the owner (`Topic::counted`); none out of reach.
    pub(crate) fn counted(&self, topic: &Topic) -> Option<AgentState> {
        self.state_of(topic).map(|_| topic.counted())
    }
}

/// What a sent message names, for the server's references block.
fn mention_refs(mentions: &[(&str, String)]) -> Value {
    mentions
        .iter()
        .map(|(kind, id)| json!({"kind": kind, "id": id}))
        .collect()
}

#[cfg(test)]
mod tests;
