//! The hub's state: its bounded, resumable event log, messages, blobs, and
//! snapshots, and the deltas a message's edits send.
use super::histories::note_copies;
use super::known::Known;
use super::*;
use std::borrow::Cow;

/// A replayable event's text, deflated once it is no longer among the newest.
pub(super) enum Event {
    Plain(Arc<String>),
    Packed { bytes: Box<[u8]>, len: usize },
}

impl Event {
    fn len(&self) -> usize {
        match self {
            Self::Plain(text) => text.len(),
            Self::Packed { len, .. } => *len,
        }
    }

    fn pack(&mut self) {
        let Self::Plain(text) = self else {
            return;
        };
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        if encoder.write_all(text.as_bytes()).is_err() {
            return;
        }
        let Ok(bytes) = encoder.finish() else {
            return;
        };
        *self = Self::Packed {
            bytes: bytes.into_boxed_slice(),
            len: text.len(),
        };
    }

    fn text(&self) -> Arc<String> {
        match self {
            Self::Plain(text) => text.clone(),
            Self::Packed { bytes, len } => {
                let mut text = String::with_capacity(*len);
                // Deflated here from valid text, so it inflates to that text.
                flate2::read::DeflateDecoder::new(&bytes[..])
                    .read_to_string(&mut text)
                    .expect("a packed event inflates");
                Arc::new(text)
            }
        }
    }
}

/// Several events as one `events` frame, which a client applies in one pass.
/// An event a later one replaces is left out: a message, topic, group, queue,
/// read marker, or task list keeps its first event's place, `type`, and `seq`
/// with its last content, so a new message stays new.
/// A `progress` event comes as the full copy in `copies` (see
/// [`State::copies`]), or not at all when the hub no longer holds it; one
/// `copies` leaves out stays a delta.
pub(crate) fn batch(
    events: &[Arc<String>],
    seq: u64,
    copies: &HashMap<String, Option<Value>>,
) -> Value {
    let mut batch: Vec<Value> = Vec::with_capacity(events.len());
    let mut places = HashMap::new();
    for text in events {
        let Ok(mut event) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        let Some(subject) = subject(&event) else {
            batch.push(event);
            continue;
        };
        if event["type"] == "progress" {
            match copies.get(&subject) {
                Some(Some(copy)) => {
                    let seq = event["seq"].take();
                    event = copy.clone();
                    event["seq"] = seq;
                }
                Some(None) => continue,
                None => {}
            }
        }
        match places.get(&subject) {
            Some(&place) => {
                let first: &mut Value = &mut batch[place];
                event["type"] = first["type"].take();
                event["seq"] = first["seq"].take();
                *first = event;
            }
            None => {
                places.insert(subject, batch.len());
                batch.push(event);
            }
        }
    }
    json!({"type": "events", "seq": seq, "events": batch})
}

/// The `progress` event taking a running turn from `before`, the copy
/// clients hold, to `after`: when only its responses from some index on, its
/// thinking, links, and references changed, and a response
/// before that index is kept.
pub(super) fn progress_delta(
    before: &wire::Message,
    after: &wire::Message,
) -> Option<wire::ProgressDelta> {
    if before.format != TextFormat::Progress
        || after.format != TextFormat::Progress
        || after.same.len() != after.responses.len()
    {
        return None;
    }
    let rest = |message: &wire::Message| {
        let mut message = message.clone();
        message.responses.clear();
        message.same.clear();
        message.thinking.clear();
        message.sources.clear();
        message.said.clear();
        message.links.clear();
        message.refs.clear();
        message.edits.clear();
        message.edits_link = None;
        message.edited = None;
        message.rev = 0;
        message
    };
    if rest(before) != rest(after) {
        return None;
    }
    // A delta only adds or changes edits, and sets a link.
    if before
        .edits
        .iter()
        .any(|held| !after.edits.iter().any(|edit| edit.key == held.key))
        || (before.edits_link.is_some() && after.edits_link.is_none())
    {
        return None;
    }
    let edits = after
        .edits
        .iter()
        .filter_map(
            |edit| match before.edits.iter().find(|held| held.key == edit.key) {
                None => Some(edit.clone()),
                Some(held) if held.files != edit.files => Some(edit.clone()),
                // Only its status moved: the files are held already.
                Some(held) if held.status != edit.status => Some(wire::LiveEdit {
                    files: Vec::new(),
                    ..edit.clone()
                }),
                Some(_) => None,
            },
        )
        .collect();
    let from = before
        .responses
        .iter()
        .zip(&after.responses)
        .enumerate()
        // A response's row can be known only later: that alone changes it too.
        .take_while(|(at, (old, new))| {
            old == new
                && before.sources.get(*at) == after.sources.get(*at)
                && before.said.get(*at) == after.said.get(*at)
        })
        .count();
    if from == 0 && !before.responses.is_empty() {
        return None;
    }
    Some(wire::ProgressDelta {
        topic: after.topic.clone(),
        id: after.id.clone(),
        base: before.rev,
        rev: after.rev,
        from: u32::try_from(from).ok()?,
        responses: after.responses[from..].to_vec(),
        same: after.same[from..].to_vec(),
        sources: after.sources.get(from..).unwrap_or_default().to_vec(),
        said: after.said.get(from..).unwrap_or_default().to_vec(),
        thinking: after.thinking.clone(),
        links: after.links.clone(),
        refs: after.refs.clone(),
        edits,
        edits_link: after
            .edits_link
            .clone()
            .filter(|link| before.edits_link.as_ref() != Some(link)),
        edited: after.edited.unwrap_or_default(),
    })
}

/// What an event carries whole, so a later event about it replaces it.
pub(super) fn subject(event: &Value) -> Option<String> {
    let (family, id) = match event["type"].as_str()? {
        "message" | "edit" => ("message", &event["message"]["id"]),
        "progress" => ("message", &event["id"]),
        "topic" => ("topic", &event["topic"]["id"]),
        "group" => ("group", &event["group"]["id"]),
        "queue" => ("queue", &event["topic"]),
        "agent_progress" => ("agent_progress", &event["topic"]),
        "chat_line" => ("chat_line", &event["topic"]),
        "read" => ("read", &event["topic"]),
        "tasks" => return Some("tasks".into()),
        "project_files" => return Some("project_files".into()),
        "list" => return Some("list".into()),
        _ => return None,
    };
    Some(format!("{family} {id}"))
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Where a snapshot of a chat's `messages` begins: its newest, and in the root chat back to the
/// oldest card that still waits for the owner, with nothing left out between.
fn snapshot_from(messages: &VecDeque<wire::Message>) -> usize {
    let newest = messages.len().saturating_sub(SNAPSHOT_MESSAGES);
    let open = messages.iter().take(newest).position(undecided);
    open.unwrap_or(newest)
}

/// Whether it is a root chat's card that still waits for the owner.
fn undecided(message: &wire::Message) -> bool {
    let card = message.secret.as_ref().filter(|_| message.topic.is_none());
    card.is_some_and(|card| card.decision.is_none())
}

/// The owner's message as one that waits for its agent, while it does.
fn waiting_receipt(message: &wire::Message) -> Option<wire::MessageReceipt> {
    let waits = message.from == Sender::Owner && message.receipt == Some(wire::Receipt::Waiting);
    waits.then(|| wire::MessageReceipt {
        topic: message.topic.clone(),
        id: message.id.clone(),
        receipt: message.receipt,
        cancellable: message.cancellable,
        reason: message.reason.clone(),
    })
}

impl State {
    /// Whether a connection is still open.
    pub(crate) fn is_open(&self, connection: u64) -> bool {
        self.open.contains(&connection)
    }

    /// Queues output for one connection; false once it closed.
    pub(crate) fn reply(&mut self, connection: u64, payload: Value) -> bool {
        if !self.open.contains(&connection) {
            return false;
        }
        self.direct.push(Direct {
            connection,
            payload,
        });
        self.wakers.wake();
        true
    }

    /// A strictly increasing identifier that survives restarts with the clock.
    pub(crate) fn next_id(&mut self) -> u64 {
        let now = (crate::app_devices::now_ms().max(0) as u64).saturating_mul(1000);
        self.persisted.last_id = now.max(self.persisted.last_id + 1);
        self.persisted.last_id
    }

    /// Writes the chats' file, synced soon after (`saves.rs`).
    pub(super) fn save(&self) -> Result<()> {
        self.saves.save(&serde_json::to_vec(&super::Written {
            persisted: &self.persisted,
            saved_ms: crate::app_devices::now_ms(),
        })?)
    }

    /// What waits for the chats' file to be synced, without this lock.
    pub(crate) fn synced(&self) -> super::saves::Synced {
        self.saves.synced()
    }

    /// The coordinator's workers as its registry reads now; devices hear each
    /// change, as a worker links or drops off, in a `workers` event.
    pub(crate) fn set_workers(&mut self, workers: Vec<wire::WorkerAddress>) {
        if self.workers == workers {
            return;
        }
        self.hold_list();
        let places = self.placements_shown();
        self.workers = workers;
        let event = json!({"type": "workers", "workers": self.workers});
        self.emit(event);
        // A host's reach moves what is kept of its chats' teams.
        self.places_moved(&places);
        self.release_list();
    }

    pub(crate) fn emit(&mut self, event: Value) {
        // No device has a hidden chat, so none hears of it.
        let topic = [
            &event["topic"],
            &event["topic"]["id"],
            &event["message"]["topic"],
        ];
        if (topic.into_iter().filter_map(Value::as_str)).any(|topic| self.hidden(topic)) {
            return;
        }
        let moves = Self::moves_the_list(&event);
        self.emit_event(event);
        if moves {
            self.list_moved();
        }
    }

    fn emit_event(&mut self, event: Value) {
        self.seq += 1;
        let mut event = event;
        event["seq"] = json!(self.seq);
        let text = Arc::new(event.to_string());
        self.event_bytes += text.len();
        self.events.push_back((self.seq, Event::Plain(text)));
        self.wakers.wake();
        if let Some(index) = self.events.len().checked_sub(PLAIN_EVENTS + 1) {
            self.events[index].1.pack();
        }
        while self.events.len() > MAX_EVENTS || self.event_bytes > MAX_EVENT_BYTES {
            let Some((_, old)) = self.events.pop_front() else {
                break;
            };
            self.event_bytes -= old.len();
        }
    }

    /// Events after `cursor`, or `None` when the device must resynchronize.
    pub(crate) fn events_after(&self, epoch: &str, cursor: u64) -> Option<Vec<Arc<String>>> {
        if epoch != self.epoch || cursor > self.seq {
            return None;
        }
        let oldest = self.events.front().map_or(self.seq + 1, |(seq, _)| *seq);
        if cursor + 1 < oldest {
            return None;
        }
        // Seqs are contiguous: the first event after `cursor` is at a known place.
        let first = usize::try_from(cursor + 1 - oldest).unwrap_or(usize::MAX);
        Some(
            self.events
                .range(first.min(self.events.len())..)
                .map(|(_, event)| event.text())
                .collect(),
        )
    }

    /// The text bytes of the events up to and including `seq`.
    #[cfg(test)]
    pub(crate) fn events_bytes_before(&self, seq: u64) -> usize {
        self.events
            .iter()
            .filter(|(at, _)| *at <= seq)
            .map(|(_, event)| event.len())
            .sum()
    }

    /// Every replayable event by seq, as sent.
    #[cfg(test)]
    pub(crate) fn recorded(&self) -> Vec<(u64, Arc<String>)> {
        self.events
            .iter()
            .map(|(seq, event)| (*seq, event.text()))
            .collect()
    }

    /// The full state for a device, without transcript history whose content
    /// it already `known`s by content key: it keeps its own copy. Devices get
    /// it as [`Self::snapshot_text`].
    #[cfg(test)]
    pub(crate) fn snapshot(
        &self,
        device: &str,
        features: wire::Features,
        known: &Known,
    ) -> wire::Snapshot {
        let (messages, joined) = self.snapshot_messages(known);
        wire::Snapshot {
            lines: self.chat_lines(),
            epoch: self.epoch.clone(),
            seq: self.seq,
            device: device.to_owned(),
            features,
            harnesses: self.harnesses.clone(),
            groups: self.wire_groups(),
            topics: self
                .persisted
                .topics
                .values()
                .filter(|topic| !topic.deleted && !self.hidden(&topic.id))
                .map(|topic| self.wire_topic(topic))
                .collect(),
            messages: messages.into_iter().map(Cow::into_owned).collect(),
            root_read: self.persisted.root_read.to_string(),
            queues: self.queues.keys().map(|topic| self.queue(topic)).collect(),
            progress: self.snapshot_progress(),
            older: self.snapshot_older(),
            joined,
            waiting: self.snapshot_waiting(),
            workers: self.workers.clone(),
            self_worker: self.worker_id.clone(),
            coordinator_web: self.coordinator_web.clone(),
            list: self.list.clone(),
            pinned: self.topic_pins(),
        }
    }

    /// [`Self::snapshot`] as its frame's JSON text, written from the
    /// messages in place: no copy of them, and no JSON tree, under the lock.
    pub(crate) fn snapshot_text(
        &self,
        device: &str,
        features: wire::Features,
        known: &Known,
    ) -> String {
        let (messages, joined) = self.snapshot_messages(known);
        #[derive(Serialize)]
        struct Frame<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            epoch: &'a str,
            seq: wire::Seq,
            device: &'a str,
            features: wire::Features,
            harnesses: &'a [wire::Harness],
            groups: Vec<wire::Group>,
            topics: Vec<wire::Topic>,
            messages: Vec<Cow<'a, wire::Message>>,
            root_read: String,
            queues: Vec<wire::Queue>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            progress: Vec<wire::AgentProgress>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            lines: Vec<wire::ChatLine>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            older: Vec<String>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            joined: Vec<String>,
            waiting: Vec<wire::MessageReceipt>,
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            workers: &'a [wire::WorkerAddress],
            #[serde(skip_serializing_if = "Option::is_none")]
            self_worker: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            coordinator_web: Option<&'a str>,
            #[serde(skip_serializing_if = "wire::ChatList::is_empty")]
            list: wire::ChatList,
            #[serde(skip_serializing_if = "wire::Pinned::is_empty")]
            pinned: wire::Pinned,
        }
        let frame = Frame {
            kind: "snapshot",
            epoch: &self.epoch,
            seq: self.seq,
            device,
            features,
            harnesses: &self.harnesses,
            groups: self.wire_groups(),
            topics: self
                .persisted
                .topics
                .values()
                .filter(|topic| !topic.deleted && !self.hidden(&topic.id))
                .map(|topic| self.wire_topic(topic))
                .collect(),
            messages,
            root_read: self.persisted.root_read.to_string(),
            queues: self.queues.keys().map(|topic| self.queue(topic)).collect(),
            progress: self.snapshot_progress(),
            lines: self.chat_lines(),
            older: self.snapshot_older(),
            joined,
            waiting: self.snapshot_waiting(),
            workers: &self.workers,
            self_worker: self.worker_id.as_deref(),
            coordinator_web: self.coordinator_web.as_deref(),
            list: self.list.clone(),
            pinned: self.topic_pins(),
        };
        serde_json::to_string(&frame).expect("wire types serialize")
    }

    /// The messages a snapshot carries, without the transcript history the device holds but with
    /// every card that waits, since a device ends one it lacks, and the chats that go on before
    /// them where nothing between is missing on the device.
    fn snapshot_messages(&self, known: &Known) -> (Vec<Cow<'_, wire::Message>>, Vec<String>) {
        let mut sent = Vec::new();
        let mut joined = Vec::new();
        let shown = |topic: &Option<String>| !topic.as_ref().is_some_and(|it| self.hidden(it));
        for (topic, messages) in self.messages.iter().filter(|(topic, _)| shown(topic)) {
            let skipped = snapshot_from(messages);
            let all = messages.iter();
            let messages = messages.iter().skip(skipped);
            // None of the live ones is an entry that shows beside them.
            let live = messages.clone().filter(|message| !message.history);
            let live: HashSet<&String> = live.flat_map(|message| &message.same).collect();
            let apart = |message: &wire::Message| {
                message.history && message.same.iter().any(|key| live.contains(key))
            };
            let goes_on = skipped > 0 || topic.as_deref().is_some_and(|topic| self.goes_on(topic));
            let conversation = self.known_conversation(topic.as_deref());
            // What it said more than once, it may have said before those sent.
            let overlap = match known.texts(&conversation).exact {
                true => known.overlap(&conversation, all, goes_on),
                false => known.overlap(&conversation, messages.clone(), goes_on),
            };
            let joined_here = match overlap.exact {
                true => overlap.settles(messages.clone()),
                false => overlap.joined,
            };
            if joined_here && goes_on {
                joined.push(topic.clone().unwrap_or_default());
            }
            let lacking = messages.filter(|message| undecided(message) || !overlap.holds(message));
            sent.extend(lacking.map(|message| {
                let new = !overlap.any() && apart(message);
                let trusted = overlap.joined || overlap.exact;
                if !(new || overlap.again(message) || trusted && apart(message)) {
                    return Cow::Borrowed(message);
                }
                let mut message = message.clone();
                message.same.clear();
                Cow::Owned(message)
            }));
        }
        joined.sort();
        (sent, joined)
    }

    /// The conversation a `hello`'s `known` keys of a chat's messages name:
    /// its `fleet_key`, the same on every endpoint, else its id.
    pub(super) fn known_conversation(&self, topic: Option<&str>) -> String {
        topic.map_or_else(String::new, |topic| {
            self.topic_fleet_key(topic)
                .unwrap_or_else(|| topic.to_owned())
        })
    }

    /// Every owner message that waits for its agent: those held here, and those only
    /// the router still follows.
    fn snapshot_waiting(&self) -> Vec<wire::MessageReceipt> {
        let held = self.messages.values().flatten().filter_map(waiting_receipt);
        let mut waiting: Vec<_> = held.chain(self.followed.iter().cloned()).collect();
        waiting.sort_by(|a, b| (&a.topic, &a.id).cmp(&(&b.topic, &b.id)));
        waiting
    }

    /// An owner message that waits and is no longer held here.
    pub(super) fn followed(
        &self,
        topic: &Option<String>,
        id: &str,
    ) -> Option<&wire::MessageReceipt> {
        self.followed
            .iter()
            .find(|held| held.topic == *topic && held.id == id)
    }

    /// The router's word on an owner message no longer held here, as after a
    /// restart: kept while it waits, and told to the devices that hold it.
    pub(super) fn follow_by_id(&mut self, receipt: wire::MessageReceipt) {
        self.followed
            .retain(|held| held.topic != receipt.topic || held.id != receipt.id);
        self.emit(wire::frame("receipt", &receipt));
        if receipt.receipt == Some(wire::Receipt::Waiting) {
            self.followed.push(receipt);
        }
    }

    /// The chats a snapshot lists that have more messages than it carries, here or in their
    /// transcripts.
    fn snapshot_older(&self) -> Vec<String> {
        let mut older: Vec<String> = self
            .messages
            .iter()
            .filter(|(topic, messages)| {
                (snapshot_from(messages) > 0
                    || topic.as_deref().is_some_and(|topic| self.goes_on(topic)))
                    && topic.as_ref().is_none_or(|topic| {
                        self.persisted
                            .topics
                            .get(topic)
                            .is_some_and(|meta| !meta.deleted && !self.hidden(topic))
                    })
            })
            .map(|(topic, _)| topic.clone().unwrap_or_default())
            .collect();
        older.sort();
        older
    }

    /// The reply to `older`: up to `limit` of a chat's messages ordered
    /// before `before`, oldest first, as clients order them. None while its transcript is read
    /// for them, as nothing held here is that old.
    pub(crate) fn older(&mut self, connection: u64, request: wire::Older) -> Option<Value> {
        let limit = older_limit(&request);
        // An empty `before` is from a device holding none of the chat: the newest.
        let before = if request.before.is_empty() {
            u64::MAX
        } else {
            request.before.parse::<u64>().unwrap_or(0)
        };
        let mut found: Vec<&wire::Message> = self
            .messages
            .get(&request.topic)
            .into_iter()
            .flatten()
            .filter(|message| order_key(message) < before)
            .collect();
        found.sort_by_key(|message| order_key(message));
        // What is not read of its transcript yet may be older still.
        let on = request.topic.as_deref().is_some_and(|topic| {
            self.goes_on(topic) || !found.is_empty() && self.histories.state(topic).is_some()
        });
        let more = found.len() > limit || on;
        let messages: Vec<_> = found[found.len().saturating_sub(limit)..]
            .iter()
            .map(|message| {
                let mut message = (*message).clone();
                self.link_refs(&mut message);
                message
            })
            .collect();
        if messages.is_empty() && self.want_page(connection, &request) {
            return None;
        }
        let copies = self.copies_beside(&request.topic, &messages);
        let mut result = older_result(request, messages, more);
        note_copies(&mut result, copies);
        Some(result)
    }

    /// The Progress of each chat a snapshot lists.
    fn snapshot_progress(&self) -> Vec<wire::AgentProgress> {
        self.progress
            .iter()
            .filter(|(topic, _)| {
                self.persisted
                    .topics
                    .get(*topic)
                    .is_some_and(|meta| !meta.deleted && !self.hidden(topic))
            })
            .map(|(topic, progress)| wire::AgentProgress {
                topic: topic.clone(),
                progress: Some(progress.clone()),
            })
            .collect()
    }

    /// The snapshot frame as tests read it, checked to be what devices get.
    #[cfg(test)]
    pub(crate) fn snapshot_json(&self) -> Value {
        let frame = wire::frame(
            "snapshot",
            &self.snapshot("device", wire::Features::default(), &Known::default()),
        );
        let text = self.snapshot_text("device", wire::Features::default(), &Known::default());
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            frame,
            "the snapshot text differs from its frame"
        );
        frame
    }

    #[cfg(test)]
    pub(crate) fn message_json(&self, topic: &Option<String>, id: &str) -> Option<Value> {
        self.message(topic, id)
            .map(|message| serde_json::to_value(message).unwrap())
    }

    pub(crate) fn message(&self, topic: &Option<String>, id: &str) -> Option<&wire::Message> {
        self.messages
            .get(topic)?
            .iter()
            .rev()
            .find(|message| message.id == id)
    }

    /// The send that was message `lost` went again, as message `id`.
    pub(super) fn note_again(&mut self, lost: String, id: &str) {
        for last in self.went_again.values_mut().filter(|last| **last == lost) {
            *last = id.to_owned();
        }
        self.went_again.insert(lost, id.to_owned());
    }

    /// The ID here of the message a reply names as `id`: as sent when it is held, else that of
    /// its last try, or of the one that stands for transcript entry `entry`, which other servers
    /// numbered otherwise.
    pub(crate) fn reply_target(
        &self,
        topic: &Option<String>,
        id: String,
        entry: Option<&str>,
    ) -> String {
        if self.message(topic, &id).is_some() {
            return id;
        }
        if let Some(last) = self.went_again.get(&id) {
            return last.clone();
        }
        let mut messages = self.messages.get(topic).into_iter().flatten();
        // The first of several is the reply's own words; a notice sent with it comes after.
        entry
            .and_then(|entry| {
                messages.find(|m| m.id == entry || m.copy_of.as_deref() == Some(entry))
            })
            .map_or(id, |message| message.id.clone())
    }

    pub(super) fn message_mut(
        &mut self,
        topic: &Option<String>,
        id: &str,
    ) -> Option<&mut wire::Message> {
        self.messages
            .get_mut(topic)?
            .iter_mut()
            .rev()
            .find(|message| message.id == id)
    }

    /// An ID this hub could have minted, in this process or an earlier one.
    /// IDs follow the clock, and the last one is not saved for every message.
    pub(super) fn issued(&self, id: &str) -> Option<u64> {
        let now = (crate::app_devices::now_ms().max(0) as u64).saturating_mul(1000) + 999;
        id.parse::<u64>()
            .ok()
            .filter(|id| *id > 0 && *id <= self.persisted.last_id.max(now))
    }

    /// Stores a message without announcing it; the caller emits the change.
    pub(super) fn push_quiet(&mut self, message: wire::Message) {
        self.track_unread(&message);
        let messages = self.messages.entry(message.topic.clone()).or_default();
        let key = order_key(&message);
        if messages.back().is_none_or(|last| order_key(last) <= key) {
            messages.push_back(message);
        } else {
            let at = messages
                .iter()
                .rposition(|shown| order_key(shown) <= key)
                .map_or(0, |index| index + 1);
            messages.insert(at, message);
        }
        let mut gone = Vec::new();
        while messages.len() > MAX_TOPIC_MESSAGES {
            // An open card stays; a message that still waits is followed on by its ID.
            let at = messages.iter().position(|message| !undecided(message));
            let oldest = messages.remove(at.unwrap_or(0));
            self.followed
                .extend(oldest.as_ref().and_then(waiting_receipt));
            gone.extend(oldest);
        }
        for message in gone {
            self.let_go(&message);
        }
    }

    /// Adds a message to its chat and tells every device. A look at an agent's terminal is only
    /// told: the chat keeps nothing of it, so it never stands for the agent's last word.
    pub(crate) fn push_message(&mut self, mut message: wire::Message) {
        if vendetta_kit::models::is_terminal_look(&message) {
            self.emit(json!({"type": "message", "message": message}));
            return;
        }
        if let Some(anchor) = message
            .anchor
            .as_ref()
            .filter(|_| message.from == Sender::Agent)
        {
            self.reply_anchor
                .insert(message.topic.clone(), anchor.clone());
        } else if message.from == Sender::Owner || message.format == TextFormat::Progress {
            self.reply_anchor.remove(&message.topic);
        }
        crate::app_wire::derive(&mut message);
        self.link_refs(&mut message);
        self.name_log(&mut message);
        self.push_quiet(message.clone());
        self.stand_for(&message.topic, &message.id);
        self.emit(json!({"type": "message", "message": message}));
        self.said_in_list(&message);
    }

    /// Marks the chat's newest message as where the owner interrupted the
    /// agent's turn, and announces it; false when the chat has none.
    pub(crate) fn mark_interrupted(&mut self, topic: &Option<String>) -> bool {
        let Some(message) = self
            .messages
            .get_mut(topic)
            .and_then(|messages| messages.back_mut())
        else {
            return false;
        };
        if message.interrupted {
            return true;
        }
        message.interrupted = true;
        let id = message.id.clone();
        self.emit_edit(topic, &id);
        true
    }

    /// Announces a stored message's new content.
    pub(super) fn emit_edit(&mut self, topic: &Option<String>, id: &str) {
        self.emit_change(topic, id, None);
    }

    /// Announces a stored message's new content at a new revision: as a
    /// `progress` event when `before`, the copy clients hold, differs from it
    /// only at the end of a running turn's responses, else as a full `edit`.
    pub(super) fn emit_change(
        &mut self,
        topic: &Option<String>,
        id: &str,
        before: Option<wire::Message>,
    ) {
        // Revisions follow the clock, so they keep growing across restarts.
        let rev = self.next_id();
        let log_chat = self.log_chat_of(topic);
        let Some(message) = self.message_mut(topic, id) else {
            return;
        };
        super::live_log::name_log(message, log_chat);
        crate::app_wire::derive(message);
        message.rev = rev;
        let mut message = message.clone();
        self.track_unread(&message);
        self.link_refs(&mut message);
        if let Some(stored) = self.message_mut(topic, id) {
            stored.refs = message.refs.clone();
        }
        self.stand_for(topic, id);
        match before.and_then(|before| progress_delta(&before, &message)) {
            Some(delta) => self.emit(wire::frame("progress", &delta)),
            None => self.emit(json!({"type": "edit", "message": message})),
        }
        self.said_in_list(&message);
    }

    /// The current copy of messages a `progress` event in `events` changed,
    /// as the full `edit` an `events` batch carries instead: a batch keeps one
    /// event per message, and deltas cannot be merged. `missed`, for the
    /// events a device missed, takes every such message; otherwise only those
    /// with more than one event here, as one delta alone still applies to the
    /// copy the device holds. `None` for one the hub no longer holds. Taken
    /// under the lock `events` was read under, so each copy is the message as
    /// of the batch's `seq`.
    pub(crate) fn copies(
        &self,
        events: &[Arc<String>],
        missed: bool,
    ) -> HashMap<String, Option<Value>> {
        let mut copies = HashMap::new();
        if events.len() < 2
            || !events
                .iter()
                .any(|text| text.contains("\"type\":\"progress\""))
        {
            return copies;
        }
        let parsed: Vec<Value> = events
            .iter()
            .filter_map(|text| serde_json::from_str(text).ok())
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for event in &parsed {
            if let Some(subject) = subject(event) {
                *counts.entry(subject).or_default() += 1;
            }
        }
        for event in &parsed {
            if event["type"] != "progress" {
                continue;
            }
            let (Some(subject), Some(id)) = (subject(event), event["id"].as_str()) else {
                continue;
            };
            if !missed && counts.get(&subject).is_some_and(|count| *count < 2) {
                continue;
            }
            let topic = event["topic"].as_str().map(str::to_owned);
            copies.entry(subject).or_insert_with(|| {
                self.message(&topic, id).map(|message| {
                    let mut message = message.clone();
                    self.link_refs(&mut message);
                    json!({"type": "edit", "message": message})
                })
            });
        }
        copies
    }

    /// The reply to `get_message`: the message as it is now.
    pub(crate) fn message_copy(&self, topic: Option<String>, id: &str) -> Value {
        let message = self.message(&topic, id).map(|message| {
            let mut message = message.clone();
            self.link_refs(&mut message);
            message
        });
        wire::frame(
            "message_copy",
            &wire::MessageCopy {
                topic,
                id: id.to_owned(),
                message,
            },
        )
    }

    pub(crate) fn add_blob(&mut self, id: String, blob: Blob) -> Result<()> {
        ensure!(
            blob.bytes.len() <= MAX_BLOB,
            "Attachment exceeds the app media bound"
        );
        // The same page in another reply is already held.
        if self.blobs.contains_key(&id) {
            self.touch_blob(&id);
            return Ok(());
        }
        if blob.owner {
            self.blob_held.insert(id.clone(), Instant::now());
        }
        self.blob_bytes += blob.bytes.len();
        self.blobs.insert(id.clone(), blob);
        self.blob_order.push_back(id);
        self.evict_blobs();
        Ok(())
    }

    /// A held blob, now the most recently read.
    pub(crate) fn touch_blob(&mut self, id: &str) -> Option<Blob> {
        let blob = self.blobs.get(id)?.clone();
        if let Some(at) = self.blob_order.iter().position(|held| held == id) {
            let id = self.blob_order.remove(at).expect("found");
            self.blob_order.push_back(id);
        }
        Some(blob)
    }

    /// A held blob as the router reads it: owner input it read is no longer
    /// held past the bound.
    pub(crate) fn take_blob(&mut self, id: &str) -> Option<Blob> {
        let blob = self.touch_blob(id)?;
        self.blob_held.remove(id);
        Some(blob)
    }

    /// Drops the least recently read blobs past the bound, but never the
    /// owner's input the router has yet to read, for up to [`BLOB_HOLD`].
    fn evict_blobs(&mut self) {
        let now = Instant::now();
        let mut at = 0;
        while self.blob_bytes > MAX_BLOB_BYTES && at < self.blob_order.len() {
            let held = self
                .blob_held
                .get(&self.blob_order[at])
                .is_some_and(|since| now.duration_since(*since) < BLOB_HOLD);
            if held {
                at += 1;
                continue;
            }
            let id = self.blob_order.remove(at).expect("in bounds");
            self.blob_held.remove(&id);
            if let Some(blob) = self.blobs.remove(&id) {
                self.blob_bytes -= blob.bytes.len();
            }
        }
    }

    pub(crate) fn register_callback(&mut self, connection: u64) -> String {
        let id = format!("c{}", self.next_id());
        if self.callbacks.len() > 256 {
            self.callbacks.clear();
        }
        self.callbacks.insert(id.clone(), connection);
        id
    }

    /// The chat and message of alert `id`'s timer, and its state.
    pub(crate) fn timer(&self, id: u64) -> Option<(Option<String>, String, wire::TimerState)> {
        let id = id.to_string();
        self.messages.iter().find_map(|(topic, messages)| {
            messages.iter().rev().find_map(|message| {
                let timer = message.timer.as_ref().filter(|timer| timer.id == id)?;
                Some((topic.clone(), message.id.clone(), timer.state))
            })
        })
    }
}

/// How many messages an `older` request takes.
pub(super) fn older_limit(request: &wire::Older) -> usize {
    let limit = request.limit.map_or(50, |limit| limit as usize);
    limit.clamp(1, wire::MAX_OLDER)
}

pub(super) fn older_result(
    request: wire::Older,
    messages: Vec<wire::Message>,
    more: bool,
) -> Value {
    wire::frame(
        "older_result",
        &wire::OlderResult {
            request: request.request,
            topic: request.topic,
            before: request.before,
            messages,
            more,
        },
    )
}

/// Where clients place a message: by its numeric ID, else just after its time.
pub(super) fn order_key(message: &wire::Message) -> u64 {
    match message.id.parse::<u64>() {
        Ok(id) if id > 0 => id,
        _ => (message.ts.max(0) as u64)
            .saturating_mul(1000)
            .saturating_add(999),
    }
}
