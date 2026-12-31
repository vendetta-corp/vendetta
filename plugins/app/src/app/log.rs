//! The message log's rows as chat messages.

use super::{Hub, State, transport::entry_message};
use crate::{app_wire as wire, media_store::Carried};
use serde_json::json;
use std::path::Path;
use vendetta_protocol::rpc::chat_log::{COORDINATOR, LogRow};

/// Whether `worker` is a person who shares chats, whose log is read at theirs.
pub(crate) fn is_shared(worker: &str) -> bool {
    wire::shared_by(worker).is_some()
}

/// Whether `row` says `name` in its data.
fn says(row: &LogRow, name: &str) -> bool {
    row.data.as_ref().is_some_and(|data| data[name] == true)
}

/// A final reply's anchor, which links name it by.
pub(crate) fn log_anchor(row: &LogRow) -> Option<String> {
    let last = row.kind == "reply" && !says(row, "interim") && !says(row, "error");
    (last && !row.text.trim().is_empty())
        .then(|| vendetta_protocol::reference::reply_anchor(&row.text))
}

/// What the owner's message that became `row` was noted by: its request, or where its harness took
/// it without one, the name its record gave the row.
pub(crate) fn sent_as(row: &LogRow) -> Option<&String> {
    row.request.as_ref().or(row.source.as_ref())
}

/// Gives the owner's `message` what it carried. Pictures its harness `stored` are the row's files.
fn carry(message: &mut wire::Message, carried: Carried, stored: bool) {
    let blobs = carried.blobs.into_iter();
    message.blobs = blobs
        .filter(|blob| !(stored && blob.mime.starts_with("image/")))
        .collect();
    for (mark, blob) in carried.spoken {
        let spoken = message.spoken.iter_mut().find(|spoken| spoken.mark == mark);
        if let Some(spoken) = spoken {
            spoken.blob = Some(blob);
        }
    }
    if !message.blobs.is_empty() {
        message.kind = carried.kind;
    }
    if message.kind == wire::Kind::Voice {
        let text = std::mem::take(&mut message.text);
        message.transcript = Some(text).filter(|text| !text.is_empty());
        message.links.clear();
    }
}

/// How many replies wait at most to have what they link copied: a page and more.
const MAX_LINKED: usize = 256;

impl Hub {
    /// Notes what the owner's message `id` carried, once it names the row it became: the row then
    /// shows it.
    pub(crate) fn note_sent(&self, state: &State, topic: &Option<String>, id: &str) {
        let messages = || state.messages.get(topic).into_iter().flatten();
        let Some(message) = messages().rev().find(|message| message.id == id) else {
            return;
        };
        let carries = !message.blobs.is_empty() || !message.spoken.is_empty();
        if let [source] = message.sources.as_slice()
            && message.from == wire::Sender::Owner
            && carries
        {
            // Not all of the row's words are the recording's where it is several messages.
            let mut same = messages().filter(|other| other.sources == message.sources);
            let kind = match message.kind {
                wire::Kind::Voice if same.nth(1).is_some() => wire::Kind::Text,
                kind => kind,
            };
            let Err(error) = self.media().record_sent(source, message, kind) else {
                return;
            };
            eprintln!("What a message carried was not noted for its row: {error:#}");
        }
    }

    /// Has the router copy what a reply of an agent of this computer links and no message brought, as
    /// one given while the app was off. A sandbox's paths name nothing here.
    fn want_linked(&self, state: &State, topic: Option<&str>, entry: &crate::HistoryEntry) {
        let own = |topic: &&str| {
            let key = state.conversation_keys.get(*topic);
            key.is_some_and(|key| vendetta_protocol::conversation_identity(key).is_some())
        };
        let (Some(topic), Some(anchor)) = (topic.filter(own), &entry.anchor) else {
            return;
        };
        let mut files = vendetta_chat_router::replies::reply_files(&entry.text, Path::new(""));
        let media = self.media();
        files.retain(|path| {
            path.is_absolute() && media.exported(Some(topic), anchor, path).is_none()
        });
        drop(media);
        if files.is_empty() {
            return;
        }
        let mut linked = self.linked.lock().unwrap();
        let known = |(of, known): &(String, crate::HistoryEntry)| {
            of == topic && known.anchor == entry.anchor
        };
        if linked.len() >= MAX_LINKED || linked.iter().any(known) {
            return;
        }
        let entry = crate::HistoryEntry {
            files,
            ..entry.clone()
        };
        linked.push_back((topic.to_owned(), entry));
        drop(linked);
        self.input_queued();
    }

    /// What `row` draws; none where it draws no message. `topic` is the app's own chat of the same
    /// conversation, which has the files its messages carried.
    pub(crate) fn log_message(
        &self,
        state: &State,
        topic: &Option<String>,
        row: &LogRow,
    ) -> Option<wire::Message> {
        // What it asks; the call's own row says the rest.
        let asked = matches!(row.kind.as_str(), "question" | "approval")
            .then(|| row.data.as_ref()?["asked"].as_str())
            .flatten();
        let owner = matches!(row.kind.as_str(), "message" | "answer");
        let thinking = row.kind == "thinking";
        let drawn = owner || thinking || row.kind == "reply" || asked.is_some();
        // Unshown: it may not be the owner's words, though it stands where those do.
        if !drawn || row.erased || says(row, "command") || says(row, "unshown") {
            return None;
        }
        let origin = row.data.as_ref().map(|data| data["origin"].clone());
        let mut entry: crate::HistoryEntry = serde_json::from_value(json!({
            "owner": owner, "text": asked.unwrap_or(&row.text), "ts_ms": row.at_ms, "key": row.key,
            "response": thinking || says(row, "interim"), "thinking": thinking,
            "anchor": log_anchor(row), "origin": origin,
        }))
        .ok()?;
        let in_group = state.in_group(topic, row);
        if row.kind == "message" && in_group.is_none() {
            crate::router::read_sender_line(&mut entry, state.me.as_deref());
        }
        // With no chat here none is known: no topic would be the root chat.
        self.want_linked(state, topic.as_deref(), &entry);
        let mut files = (entry.anchor.as_ref().zip(topic.as_deref()))
            .map(|(anchor, topic)| {
                let names =
                    || vendetta_chat_router::replies::reply_files(&entry.text, Path::new("/"));
                self.media().reply_files(Some(topic), anchor, names)
            })
            .unwrap_or_default();
        if entry.anchor.is_some()
            && let Some((text, pages)) = state.linked_pages(topic.as_deref(), &entry.text)
        {
            entry.text = text;
            files.extend(pages);
        }
        let carried = (sent_as(row).filter(|_| owner)).and_then(|name| self.media().carried(name));
        let said = !entry.text.trim().is_empty();
        let message = said.then(|| entry_message(self, state, topic, &entry, files));
        // Files alone.
        let bare = || {
            let from = match owner {
                true => wire::Sender::Owner,
                false => wire::Sender::Agent,
            };
            let text = String::new();
            let kind = wire::Kind::Text;
            wire::Message::new(String::new(), None, from, row.at_ms, kind, text)
        };
        let some = !row.files.is_empty() || carried.is_some();
        let mut message = message.flatten().or_else(|| some.then(bare))?;
        if let Some(carried) = carried {
            carry(&mut message, carried, !row.files.is_empty());
        }
        // Its views know the chat a message is in by the row's.
        message.topic = Some(row.chat.clone());
        message.id = format!("{}.{}", row.chat, row.key);
        message.history = true;
        message.reply_to = row.about.map(|key| format!("{}.{key}", row.chat));
        message.client_id = request_of(row);
        message.in_group = in_group;
        message.receipt = match row.state.as_deref() {
            Some("waiting" | "given") => Some(wire::Receipt::Waiting),
            Some("read") => Some(wire::Receipt::Read),
            Some("refused") => Some(wire::Receipt::Dropped),
            Some("cancelled") => Some(wire::Receipt::Cancelled),
            _ => None,
        };
        Some(message)
    }
}

/// What an app sent the owner's row as. A group's keeper names that as the row's source.
pub(crate) fn request_of(row: &LogRow) -> Option<String> {
    let sent = || row.source.as_deref()?.strip_prefix("send:");
    row.request.clone().or_else(|| sent().map(str::to_owned))
}

/// What a group's row says of who wrote it.
fn in_group(row: &LogRow) -> wire::InGroup {
    let data = |name: &str| row.data.as_ref().map(|data| &data[name]);
    let no = |no: &serde_json::Value| no.as_u64().and_then(|no| u32::try_from(no).ok());
    let to = data("to").and_then(serde_json::Value::as_array);
    wire::InGroup {
        n: row.n.unwrap_or_default().cast_unsigned(),
        by: data("from").and_then(no).unwrap_or(wire::GROUP_OWNER),
        to: to.into_iter().flatten().filter_map(no).collect(),
        cut: says(row, "cut"),
    }
}

impl State {
    /// Who wrote `row` and whom it asks, in a chat that is a group.
    pub(crate) fn in_group(&self, topic: &Option<String>, row: &LogRow) -> Option<wire::InGroup> {
        self.group_chat_of(topic.as_deref()?)?;
        Some(in_group(row))
    }

    /// The chat of a conversation of `worker`, as that worker names it.
    pub(crate) fn log_topic(&self, worker: &str, conversation: &str) -> Option<String> {
        let key = self.log_key(worker, conversation)?;
        let bound = self.chats.get(&key).cloned();
        bound.or_else(|| self.topic_of_group_key(&key))
    }

    /// A conversation of `worker`, as this endpoint names it.
    pub(crate) fn log_key(&self, worker: &str, conversation: &str) -> Option<String> {
        // One a person shares has theirs in it, and on the coordinator the worker they share with.
        // The coordinator's own log has the groups alone, which no worker's id is around.
        let is_own = worker.is_empty() || self.own_id() == Some(worker);
        match is_own || is_shared(worker) || worker == COORDINATOR {
            true => Some(conversation.to_owned()),
            false => vendetta_protocol::worker_key(worker, conversation),
        }
    }

    /// The worker whose log this app reads its own chats in.
    pub(crate) fn log_worker(&self) -> String {
        self.own_id().unwrap_or_default().to_owned()
    }
}
