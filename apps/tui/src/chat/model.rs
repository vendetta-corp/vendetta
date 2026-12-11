//! The chat view's state: the kit's chat engine fed the link's frames, the
//! link's state, and what this device keeps per chat (its transcript view and
//! draft). Requests go out through `outbox` as the apps send them; what a
//! frame changed comes back as [`Changed`], so the view redraws only that.
use super::session::{Incoming, Link, Resume};
use super::transcript::TranscriptView;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use vendetta_kit::chat::{Chat, Effect, KNOWN_KEYS};
use vendetta_kit::connect::{Endpoints, Worker};
use vendetta_kit::models::{AgentState, Delivery, Sender, Topic};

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
}

impl Changed {
    pub(crate) fn any(self) -> bool {
        self.list || self.open || self.link
    }

    fn merge(&mut self, other: Changed) {
        self.list |= other.list;
        self.open |= other.open;
        self.link |= other.link;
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
    /// A shared chat's other people, for the @ menu.
    People(String),
    /// A note to a shared chat's people.
    Note(String),
    /// One of the chat menu's agent actions; the toast once done.
    Agent(String, String),
    /// A restart; one refused as busy offers Force restart.
    Restart(String),
    /// A plugin's item in the chat menu: the chat, the plugin.
    Plugin(String, String),
    /// Usage & context's read of a chat's agent.
    Info(String),
    /// A running agent's new model or effort: the chat, its provider.
    Choice(String, String),
}

/// Usage & context for one chat.
#[derive(Default)]
pub(crate) struct Info {
    pub read: Option<(super::usage::Info, i64)>,
    pub error: Option<String>,
    /// When the last read went.
    pub asked_ms: i64,
}

struct Request {
    kind: Pending,
    /// A stop or interrupt goes again once when its connection drops
    /// unanswered (docs/app-protocol.md, Requests): its frame, and whether
    /// it went again.
    again: Option<(Value, bool)>,
}

/// A send the last connection wrote and heard nothing of.
struct Unanswered {
    frame: Value,
    again: bool,
}

pub(crate) struct Model {
    pub chat: Chat,
    pub link: Link,
    /// The link's endpoints, as the kit holds them: which serves now, the
    /// paired worker, and what is out of reach.
    pub endpoints: Option<Endpoints>,
    /// The fleet's workers with their OS and icon, as the last frame named them.
    pub workers: Vec<vendetta_app_wire::WorkerAddress>,
    /// The chat shown, by topic.
    pub open: Option<String>,
    pub chats: HashMap<String, ChatUi>,
    /// The open tasks the @ menu offers: ID, title, project.
    pub tasks: Vec<(String, String, String)>,
    /// The plugins' contributions, as the last `ui` frame listed them.
    pub contributions: Vec<Value>,
    /// Chats pinned first in the list, in pin order, as the apps keep them
    /// per device.
    pub pins: Vec<String>,
    /// Usage & context by chat: the last reply read and when, and why the
    /// last read failed.
    pub infos: HashMap<String, Info>,
    /// A plugin page an action's result asked to open: plugin, page.
    pub follow: Option<(String, String)>,
    /// The chat whose restart the worker refused as busy: the view asks
    /// whether to force it.
    pub force_restart: Option<String>,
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
    /// Chats a request is running for, to show it.
    pub busy: HashSet<String>,
    /// A conversation, by its hash, to open once a chat names it: a new agent's.
    pub wanted: Option<(String, std::time::Instant)>,
    resume: Option<Arc<Mutex<Resume>>>,
    unanswered: HashMap<String, Unanswered>,
    requests: HashMap<String, Request>,
    /// Lost sends already sent again, or that could not be.
    resent: HashSet<String>,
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
            open: None,
            chats: HashMap::new(),
            commands: HashMap::new(),
            people: HashMap::new(),
            notes_sent: Vec::new(),
            tasks: Vec::new(),
            contributions: Vec::new(),
            pins: Vec::new(),
            infos: HashMap::new(),
            follow: None,
            force_restart: None,
            tasks_asked: false,
            outbox: Vec::new(),
            toast: None,
            busy: HashSet::new(),
            wanted: None,
            resume,
            unanswered: HashMap::new(),
            requests: HashMap::new(),
            sending: HashMap::new(),
            leftover: HashMap::new(),
            resendable: std::collections::VecDeque::new(),
            local_files: HashMap::new(),
            fetching: HashMap::new(),
            opening_media: HashSet::new(),
            previews_asked: HashSet::new(),
            arrived: Vec::new(),
            open_folder: crate::chat::attach::folder("open"),
            resent: HashSet::new(),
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

    /// The worker serving directly while the coordinator is silent.
    pub(crate) fn direct(&self) -> Option<Worker> {
        self.endpoints.as_ref().and_then(Endpoints::direct)
    }

    /// The icon of a chat's worker, as the kit picks it from the worker's OS
    /// and the owner's choice; none off a coordinator.
    pub(crate) fn worker_icon(&self, topic: &Topic) -> Option<String> {
        let worker = topic.worker.as_ref()?;
        let known = self.workers.iter().find(|known| known.id == worker.id);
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
                self.endpoints = Some(reach.0);
                Changed {
                    list: true,
                    open: true,
                    link: true,
                }
            }
            Incoming::Paired { error } => {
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

    fn link_changed(&mut self, link: Link) -> Changed {
        let mut changed = Changed {
            link: true,
            ..Changed::default()
        };
        if link != Link::Online && self.link == Link::Online {
            // Sends the old connection carried hear nothing more: each goes
            // again once on the next; one that already did waits as failed.
            self.unanswered.retain(|_, held| !held.again);
            let keep = self.held();
            if !self.chat.fail_unconfirmed_except(&keep).is_empty() {
                changed.open = true;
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
                    Err("The connection dropped before Vendetta replied; check the chat before trying again.".into()),
                );
            }
            self.keep_resume(true);
        }
        if link == Link::Online && self.link != Link::Online {
            self.link = link;
            self.send_unanswered();
            self.resume_uploads();
            // Agents may have changed while away: each chat asks again.
            self.commands.clear();
            self.people.clear();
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

    /// Sends, stops, and interrupts the last connection wrote and heard
    /// nothing of go again once, under the same IDs.
    fn send_unanswered(&mut self) {
        let ids: Vec<String> = self.unanswered.keys().cloned().collect();
        for client_id in ids {
            let sending = self
                .chat
                .find_local(&client_id)
                .is_some_and(|m| m.delivery == Some(Delivery::Sending));
            let held = self.unanswered.get_mut(&client_id).expect("listed");
            if held.again || !sending {
                if !sending {
                    self.unanswered.remove(&client_id);
                }
                continue;
            }
            held.again = true;
            let frame = held.frame.clone();
            self.outbox.push(frame);
        }
        for request in self.requests.values_mut() {
            if let Some((frame, sent)) = &mut request.again
                && !*sent
            {
                *sent = true;
                self.outbox.push(frame.clone());
            }
        }
    }

    /// Where the next `hello` resumes; known keys only when asked, as they cost a pass.
    fn keep_resume(&self, known: bool) {
        let Some(resume) = &self.resume else {
            return;
        };
        let Ok(mut resume) = resume.lock() else {
            return;
        };
        resume.epoch.clone_from(&self.chat.state.epoch);
        resume.seq = self.chat.state.seq;
        if known {
            resume.known = self.chat.known_keys(KNOWN_KEYS);
        }
    }

    fn frame(&mut self, frame: &Value) -> Changed {
        // The plugins' contributions and their actions' replies are the
        // app's, not the chat engine's.
        if matches!(frame["type"].as_str(), Some("ui" | "ui_action_result")) {
            return self.passed(frame);
        }
        let effects = self.chat.apply(frame);
        let mut changed = self.changes();
        let events: Vec<&Value> = if frame["type"] == "events" {
            frame["events"]
                .as_array()
                .map(|list| list.iter().collect())
                .unwrap_or_default()
        } else {
            vec![frame]
        };
        for effect in effects {
            changed.merge(self.effect(effect, frame, &events));
        }
        // Not every event reaches the engine's effects: the lost sends and
        // upload statuses come as they are.
        for event in &events {
            if matches!(
                event["type"].as_str(),
                Some("snapshot" | "welcome" | "workers")
            ) && let Some(workers) = event["workers"].as_array().filter(|w| !w.is_empty())
            {
                // An empty list keeps the one known, as the kit's endpoints do.
                self.workers = workers
                    .iter()
                    .filter_map(|worker| serde_json::from_value(worker.clone()).ok())
                    .collect();
                changed.list = true;
                changed.open = true;
            }
            if frame["type"] == "events"
                && matches!(event["type"].as_str(), Some("ui" | "ui_action_result"))
            {
                changed.merge(self.passed(event));
            }
            if event["type"] == "lost" {
                self.send_lost(event);
                changed.open = true;
            }
            if event["type"] == "upload_status" {
                changed.merge(self.upload_status(event));
            }
        }
        if let Some((conversation, since)) = self.wanted.clone() {
            let found = self
                .chat
                .state
                .topics
                .values()
                .find(|t| {
                    t.conversation.as_deref() == Some(&conversation)
                        || t.fleet_key.as_deref() == Some(&conversation)
                })
                .map(|t| t.id.clone());
            if let Some(topic) = found {
                self.wanted = None;
                self.open_chat(&topic);
                changed.list = true;
                changed.open = true;
            } else if since.elapsed() > std::time::Duration::from_secs(30) {
                self.wanted = None;
            }
        }
        self.keep_resume(false);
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
            || changes.dropped;
        Changed {
            // Titles, states, unread counts, and activity all show in the list.
            list: !changes.topics.is_empty() || changes.groups || !changes.messages.is_empty(),
            open: open_changed,
            link: false,
        }
    }

    fn effect(&mut self, effect: Effect, frame: &Value, events: &[&Value]) -> Changed {
        let passed = |index: Option<usize>| match index {
            Some(index) => events.get(index).copied().unwrap_or(&Value::Null),
            None => frame,
        };
        match effect {
            Effect::Sent { client_id, .. } => {
                self.unanswered.remove(&client_id);
                self.settled(&client_id);
            }
            Effect::SendFailed {
                client_id,
                message,
                reason,
            } => {
                self.unanswered.remove(&client_id);
                self.settled(&client_id);
                // A new agent still starting takes it in its queue, as the apps do.
                if reason.as_deref() == Some("starting")
                    && let Some(local) = self.chat.find_local(&client_id).cloned()
                    && let Some(topic) = local.topic.clone()
                {
                    self.chat.discard(&client_id);
                    self.queue(&topic, &local.text);
                    return self.changes();
                }
                self.toast = Some((message, true));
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
                    link: false,
                };
            }
            Effect::Pass(index) => return self.passed(passed(index)),
            Effect::Connected
            | Effect::Paired { .. }
            | Effect::Incoming { .. }
            | Effect::Alerted { .. }
            | Effect::Unshared { .. }
            | Effect::ProjectFiles(_) => {}
        }
        Changed::default()
    }

    /// A frame the engine leaves to the app: results, toasts, refusals.
    fn passed(&mut self, frame: &Value) -> Changed {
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
                    Err(failure(frame))
                } else {
                    Ok(frame.clone())
                };
                return self.settle(&id, outcome);
            }
            "toast" => {
                if let Some(text) = frame["text"].as_str() {
                    self.toast = Some((text.to_owned(), frame["warning"] == true));
                }
            }
            "tasks" => {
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
            // Tasks are only offered: a hub that can't list them leaves the @ menu its agents.
            "error" if frame["request"] == "tasks" => {}
            "blob" => self.fetched(frame),
            "media_result" => self.media_result(frame),
            "error" => {
                let message = failure(frame);
                match frame["id"].as_str().or(frame["request"].as_str()) {
                    Some(id) if self.requests.contains_key(id) => {
                        return self.settle(id, Err(message));
                    }
                    Some(id) if self.fetch_refused(id, &message) => {}
                    _ => self.toast = Some((message, true)),
                }
            }
            "agents_result" | "notes_result" => {
                let Some(id) = frame["request"].as_str().map(str::to_owned) else {
                    return Changed::default();
                };
                let outcome = if frame["ok"] == true {
                    Ok(frame["value"].clone())
                } else if frame["uncertain"] == true {
                    Err(format!(
                        "{} It may have happened; check the chat before trying again.",
                        failure(frame)
                    ))
                } else {
                    Err(failure(frame))
                };
                return self.settle(&id, outcome);
            }
            "queue_result" => {
                let Some(id) = frame["request"].as_str().map(str::to_owned) else {
                    return Changed::default();
                };
                let outcome = if frame["ok"] == false {
                    Err(failure(frame))
                } else {
                    Ok(Value::Null)
                };
                return self.settle(&id, outcome);
            }
            _ => {}
        }
        Changed::default()
    }

    fn settle(&mut self, id: &str, outcome: Result<Value, String>) -> Changed {
        let Some(request) = self.requests.remove(id) else {
            return Changed::default();
        };
        let mut changed = Changed {
            open: true,
            ..Changed::default()
        };
        match (&request.kind, outcome) {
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
            (Pending::Delete(topic), Ok(_)) => {
                self.toast = Some(("Deleted".into(), false));
                if self.open.as_deref() == Some(topic) {
                    self.open = None;
                }
                changed.list = true;
            }
            (Pending::Stop(_) | Pending::ForceStop(_), Ok(value)) => {
                if value["stopping"] == true {
                    self.toast = Some(("Stopping".into(), false));
                }
            }
            (Pending::Rename(_) | Pending::Interrupt(_) | Pending::Queue(_), Ok(_)) => {}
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
            (Pending::Agent(_, done), Ok(_)) => {
                if !done.is_empty() {
                    self.toast = Some((done.clone(), false));
                }
            }
            (Pending::Plugin(_, plugin), Ok(result)) => {
                if let Some(notice) = result["notice"].as_str().filter(|n| !n.is_empty()) {
                    self.toast = Some((notice.to_owned(), false));
                }
                // A page it asks to show opens on the Overview.
                if let Some(page) = result["on"]["page"].as_str() {
                    self.follow = Some((plugin.clone(), page.to_owned()));
                }
            }
            (Pending::Restart(_), Ok(_)) => self.toast = Some(("Restarted".into(), false)),
            (Pending::Restart(topic), Err(message))
                if vendetta_kit::restart::offers_force(&message) =>
            {
                self.force_restart = Some(topic.clone());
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
            (Pending::Info(topic), Err(message)) => {
                self.infos.entry(topic.clone()).or_default().error = Some(message);
            }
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
            (_, Err(message)) => self.toast = Some((message, true)),
        }
        let topic = topic_of(&request.kind);
        if !self.requests.values().any(|r| topic_of(&r.kind) == topic) {
            self.busy.remove(&topic);
        }
        changed
    }

    /// Sends Vendetta lost in a restart before passing them on go again once,
    /// under their own IDs, with the files and mentions this run still holds
    /// (`resendable`, never saved); one whose files are gone stays unsent.
    fn send_lost(&mut self, event: &Value) {
        for lost in event["sends"].as_array().into_iter().flatten() {
            let (Some(client_id), Some(id)) = (
                lost["client_id"].as_str(),
                lost["id"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| lost["id"].as_u64().map(|n| n.to_string())),
            ) else {
                continue;
            };
            if self.unanswered.contains_key(client_id) || !self.resent.insert(client_id.into()) {
                continue;
            }
            let topic = lost["topic"].as_str();
            let copy = self
                .chat
                .find(topic, &id)
                .or_else(|| self.chat.find_local(client_id))
                .filter(|m| m.id == id && m.from == Sender::Owner)
                .cloned();
            let Some(copy) = copy else {
                continue;
            };
            if !self.send_lost_again(client_id, &copy) {
                self.toast = Some(("Vendetta restarted before your message reached its agent; its attachments are not here to send again.".into(), true));
            }
        }
    }

    // MARK: Requests

    fn request(&mut self, kind: Pending, mut frame: Value, again: bool) {
        if !self.online() {
            self.toast = Some(("Offline. Nothing was sent.".into(), true));
            return;
        }
        let id = self.next_id("req");
        frame["request"] = json!(id);
        self.busy.insert(topic_of(&kind));
        self.outbox.push(frame.clone());
        self.requests.insert(
            id,
            Request {
                kind,
                again: again.then_some((frame, false)),
            },
        );
    }

    /// Adds a message to the chat's queue, for after the agent's turn.
    pub(crate) fn queue(&mut self, topic: &str, text: &str) {
        self.queue_naming(topic, text, &[]);
    }

    /// Queues a message that names agents or tasks with @.
    pub(crate) fn queue_naming(&mut self, topic: &str, text: &str, mentions: &[(&str, String)]) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let mut frame = json!({"type": "queue", "topic": topic, "action": "add", "text": text});
        if !mentions.is_empty() {
            frame["mentions"] = mention_refs(mentions);
        }
        self.request(Pending::Queue(topic.to_owned()), frame, false);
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

    /// Queues again what a restart dropped from a chat's queue, or lets it go.
    pub(crate) fn restore_dropped(&mut self, topic: &str, again: bool) {
        let items = self.chat.forget_dropped(topic);
        if again {
            for item in items {
                self.queue(topic, &item.text);
            }
        }
    }

    /// A button on a message: a card's choice, Send now (`n:now`), or Cancel (`n:cancel`).
    pub(crate) fn press(&mut self, topic: Option<&str>, message: &str, data: &str) {
        if !self.online() {
            self.toast = Some(("Offline. Nothing was sent.".into(), true));
            return;
        }
        let request = self.next_id("press");
        self.outbox.push(json!({"type": "press", "topic": topic, "message": message, "data": data, "request": request}));
    }

    pub(crate) fn rename(&mut self, topic: &str, name: &str) {
        self.request(
            Pending::Rename(topic.to_owned()),
            json!({"type": "agents", "action": "rename", "args": {"topic": topic, "name": name.trim()}}),
            false,
        );
    }

    pub(crate) fn delete(&mut self, topic: &str) {
        self.request(
            Pending::Delete(topic.to_owned()),
            json!({"type": "agents", "action": "delete", "args": {"topic": topic}}),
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
        self.infos.entry(topic.to_owned()).or_default().asked_ms = super::now_ms();
        self.request(
            asking,
            json!({"type": "agents", "action": "info", "args": {"topic": topic}}),
            false,
        );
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

    /// One of the chat menu's agent actions, as the apps send it: `done` is
    /// the toast once it is.
    pub(crate) fn agent_action(&mut self, topic: &str, action: &str, args: Value, done: &str) {
        let kind = if action == "restart" {
            Pending::Restart(topic.to_owned())
        } else {
            Pending::Agent(topic.to_owned(), done.to_owned())
        };
        self.request(
            kind,
            json!({"type": "agents", "action": action, "args": args}),
            false,
        );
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
        if asking || self.commands.contains_key(topic) || !self.online() {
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

    /// Opens a chat: marks it read and asks for its commands.
    pub(crate) fn open_chat(&mut self, topic: &str) {
        self.open = Some(topic.to_owned());
        self.ui(topic);
        self.mark_read(topic);
        self.ask_commands(topic);
        // Who shares it may have changed since: asked again once named.
        self.people.remove(topic);
    }

    /// Marks the chat read up to its newest agent message, as the apps do
    /// on opening it and scrolling to its end.
    pub(crate) fn mark_read(&mut self, topic: &str) {
        if let Some(upto) = self.chat.mark_all_read(Some(topic))
            && self.online()
        {
            self.outbox
                .push(json!({"type": "read", "topic": topic, "upto": upto.to_string()}));
        }
    }

    /// Mark all as read: every chat, in one request.
    pub(crate) fn mark_all_read(&mut self) {
        let topics: Vec<String> = self.chat.state.topics.keys().cloned().collect();
        let mut reads = Vec::new();
        for topic in topics {
            if let Some(upto) = self.chat.mark_all_read(Some(&topic)) {
                reads.push(json!({"topic": topic, "upto": upto.to_string()}));
            }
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
        let Some(before) = self.chat.load_older(Some(topic)) else {
            return false;
        };
        let request = self.next_id("older");
        self.outbox.push(json!({"type": "older", "request": request, "topic": topic, "before": before, "limit": 50}));
        true
    }

    /// Retry on a chat whose history read failed: the server reads it again,
    /// and the topic's `history` says how it went. No reply.
    pub(crate) fn retry_history(&mut self, topic: &str) {
        if !self.online() {
            self.toast = Some(("Offline. Nothing was sent.".into(), true));
            return;
        }
        let frame = vendetta_app_wire::RetryHistory {
            topic: topic.to_owned(),
        };
        let mut frame = serde_json::to_value(frame).unwrap_or_default();
        frame["type"] = json!("retry_history");
        self.outbox.push(frame);
    }

    /// Opens the chat of a conversation by its hash once one names it.
    pub(crate) fn want(&mut self, conversation: String) {
        self.wanted = Some((conversation, std::time::Instant::now()));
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
}

/// What a sent message names, for the server's references block.
fn mention_refs(mentions: &[(&str, String)]) -> Value {
    mentions
        .iter()
        .map(|(kind, id)| json!({"kind": kind, "id": id}))
        .collect()
}

fn topic_of(kind: &Pending) -> String {
    match kind {
        Pending::Commands(t)
        | Pending::Rename(t)
        | Pending::Delete(t)
        | Pending::Stop(t)
        | Pending::ForceStop(t)
        | Pending::Interrupt(t)
        | Pending::Queue(t)
        | Pending::People(t)
        | Pending::Note(t)
        | Pending::Agent(t, _)
        | Pending::Restart(t)
        | Pending::Plugin(t, _)
        | Pending::Info(t)
        | Pending::Choice(t, _) => t.clone(),
    }
}

#[cfg(test)]
mod tests;
