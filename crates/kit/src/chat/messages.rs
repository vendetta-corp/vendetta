//! Message queries, upsert/merge, outgoing placeholders, read markers, and persistence for [`super::Chat`].

use super::Chat;
use super::state::{
    Changes, FORMAT, MAX_MESSAGES, PAIRED, PLACED, State, UNCONFIRMED, Unplaced, delivery, key,
    later, reason, sent, sort_key,
};
use crate::models::{AgentState, Delivery, Message, Sender, Topic};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use vendetta_app_wire as wire;
use vendetta_app_wire::copies::{Copies, EARLY_MS, Shown, pair};

/// Whether a message adds to a chat's unread count; a muted chat's own replies
/// never do, since the owner muted them.
fn counts(message: &Message, muted: bool) -> bool {
    if muted {
        message.counts_unread_muted()
    } else {
        message.counts_unread()
    }
}

/// The newest of a chat's messages that no folded routine run holds: the card, its
/// work and its routine replies leave the row as they were.
fn latest(list: &[Message]) -> Option<&Message> {
    let spans = crate::rows::routine_spans(list);
    list.iter().enumerate().rev().find_map(|(at, m)| {
        let held = spans
            .iter()
            .any(|&(first, end, _)| (first..end).contains(&at));
        (!held && !m.routine).then_some(m)
    })
}

/// When a chat holding `list` was last active: its newest message's time outside a folded
/// routine run. One holding routine runs alone counts from the oldest message held.
pub fn last_active(list: &[Message]) -> Option<i64> {
    latest(list).or(list.first()).map(|m| m.ts)
}

/// What a chat waits on the owner for.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Asking {
    /// The message whose buttons answer it here; none while only its terminal can, or only
    /// the person who shares it.
    pub message: Option<String>,
    /// What it asks, in one line.
    pub text: Option<String>,
    /// The same as a list's row says it (`chat_row::asks_in_row`).
    pub row: Option<String>,
    /// Whether `text` is all of it (`chat_row::says_all`): an approval may be allowed beside it
    /// alone.
    pub whole: bool,
}

/// The message `id` names among those `find` knows, as a chat shows it (`Chat::shown`).
pub fn named<'a>(id: &str, find: impl Fn(&str) -> Option<&'a Message>) -> Option<Message> {
    if let Some(message) = find(id) {
        return Some(message.clone());
    }
    let (held, index) = id.rsplit_once('~')?;
    let index: usize = index.parse().ok()?;
    let message = find(held)?;
    let count = message.responses.as_ref().map_or(0, Vec::len);
    (index < count).then(|| message.displayed().swap_remove(index))
}

impl Chat {
    // MARK: Messages

    pub fn find(&self, topic: Option<&str>, id: &str) -> Option<&Message> {
        self.state
            .messages
            .get(&key(topic))?
            .iter()
            .find(|m| m.id == id)
    }

    /// A chat's messages as they came, whatever it is drawn from.
    pub fn list(&self, k: &str) -> &[Message] {
        self.state.messages.get(k).map_or(&[], Vec::as_slice)
    }

    /// The owner's message sent under `client_id`, its local placeholder or the server's copy.
    pub fn find_local(&self, client_id: &str) -> Option<&Message> {
        self.state
            .messages
            .values()
            .flatten()
            .find(|m| m.from == Sender::Owner && m.client_id.as_deref() == Some(client_id))
    }

    /// The owner's send in a chat set aside (`unclaimed`), which no chat shows.
    pub fn find_aside(&self, client_id: &str) -> Option<&Message> {
        let mut aside = self.state.unclaimed.values().flatten();
        aside.find(|m| m.from == Sender::Owner && m.client_id.as_deref() == Some(client_id))
    }

    /// The owner's messages that wait where no chat shows them: not confirmed, to go again, or
    /// not sent yet, and in a chat the server doesn't list. Oldest first.
    pub fn unplaced(&self) -> Vec<Unplaced> {
        let mut waiting: Vec<(&String, &Message)> = (self.state.unclaimed.iter())
            .flat_map(|(key, held)| held.iter().map(move |m| (key, m)))
            .filter(|(_, m)| {
                m.is_unconfirmed() && m.delivery == Some(Delivery::Failed)
                    || m.is_held()
                    || m.due && m.keeps()
            })
            .collect();
        waiting.sort_by_key(|(_, m)| m.ts);
        let unplaced = |(key, m): (&String, &Message)| Unplaced {
            chat: (self.state.unclaimed_titles.get(key).cloned()).unwrap_or_default(),
            message: m.clone(),
        };
        waiting.into_iter().map(unplaced).collect()
    }

    /// Puts one of those (`unplaced`) in the chat the owner picked, where it
    /// waits as it did: one not confirmed for Send again, one never sent for its server. What it replied to is of the other chat. It is a new message
    /// there, `new_id`, its files' local names with it: a server that knows the old ID would answer
    /// with what it did in the other chat, and run nothing in this one.
    pub fn place(&mut self, client_id: &str, topic: &str, new_id: &str) {
        let own = |m: &Message| {
            (m.is_unconfirmed() || m.keeps()) && m.client_id.as_deref() == Some(client_id)
        };
        let mut placed = Vec::new();
        for held in self.state.unclaimed.values_mut() {
            placed.extend(held.extract_if(.., |m| own(m)));
        }
        if placed.is_empty() {
            return;
        }
        for message in &mut placed {
            if message.keeps() && !message.is_held() {
                // Written there: it goes in this chat only as the owner says so.
                message.fail(UNCONFIRMED);
                (message.receipt, message.reason, message.cancellable) = (None, None, false);
            }
            message.reply_to = None;
            message.id = format!("local-{new_id}");
            message.client_id = Some(new_id.to_owned());
            let old = format!("local-{client_id}-");
            for blob in &mut message.blobs {
                if let Some(rest) = blob.id.strip_prefix(&old) {
                    blob.id = format!("local-{new_id}-{rest}");
                }
            }
            (message.first_ms, message.device, message.unheard) = (None, None, 0);
            if !message.went_to.is_empty() || message.error.as_deref() == Some(UNCONFIRMED) {
                message.went_to = vec![PLACED.to_owned()];
            }
            if let Some(mut frame) = (message.unsent.as_deref())
                .and_then(|frame| serde_json::from_str::<Value>(frame).ok())
                && let Some(fields) = frame.as_object_mut()
            {
                fields.remove("reply_to");
                fields.insert("client_id".into(), new_id.into());
                message.unsent = Some(frame.to_string());
            }
        }
        self.changes.unplaced = true;
        self.upsert_all(retopic(placed, topic).collect());
    }

    /// [`Self::find_local`], or [`Self::find_aside`].
    pub fn find_send(&self, client_id: &str) -> Option<&Message> {
        self.find_local(client_id)
            .or_else(|| self.find_aside(client_id))
    }

    /// The transcript entry message `id` of a chat stands for, which every server names alike: a
    /// reply names it too (`reply_entry`), as a live message's ID is its own server's. Only for an
    /// agent's final reply: a notice sent with it has the same entry.
    pub fn reply_entry(&self, topic: Option<&str>, id: &str) -> Option<&str> {
        let message = self.find(topic, id)?;
        if message.history || message.from != Sender::Agent || message.anchor.is_none() {
            return None;
        }
        let entry = message.copy_of.as_deref();
        entry.or_else(|| message.copies.ids().next())
    }

    /// What is held, each with its chat's conversation (`app_wire::known_key`), the newest of each
    /// chat before the rest, newest first, at most `limit`: a `hello` lists it as `known`, so the server sends only the transcript
    /// history missing here. A transcript's entry goes by its ID, `#ID`, `#ID+` where a reply is
    /// known to show it and `#ID+LIVE` where the owner's message LIVE is; another live message by its content keys (`same`) and time,
    /// `KEY@MS`, a running turn's with a `+`.
    pub fn known_keys(&self, limit: usize) -> Vec<String> {
        let mut all: Vec<&Message> = self.state.messages.values().flatten().collect();
        all.sort_by_key(|a| std::cmp::Reverse(a.ts));
        // One being sent is not the server's yet: it says itself which it is.
        all.retain(|m| m.delivery != Some(Delivery::Rejected) && !m.id.starts_with("local-"));
        let mut chats = HashSet::new();
        let (newest, rest): (Vec<&Message>, Vec<&Message>) =
            all.into_iter().partition(|m| chats.insert(&m.topic));
        newest
            .into_iter()
            .chain(rest)
            .flat_map(|m| {
                let conversation = m.topic.as_deref().map_or("", |topic| {
                    self.state
                        .topics
                        .get(topic)
                        .and_then(|t| t.fleet_key.as_deref())
                        .unwrap_or(topic)
                });
                let turn = m.format == wire::TextFormat::Progress;
                let entries = m.history.then_some(m.id.as_str());
                let entries: Vec<&str> = entries.into_iter().chain(m.copies.ids()).collect();
                let live = entries.is_empty() || turn && !m.history;
                // One a reply shows says nothing of the prompt before it; which prompt shows one
                // is named, as the server may know better by now.
                let shown = match (m.history, m.from) {
                    (true, _) => String::new(),
                    (false, Sender::Agent) => "+".to_owned(),
                    (false, Sender::Owner) => format!("+{}", m.id),
                };
                let entries = entries.into_iter().map(|id| format!("#{id}{shown}"));
                let mark = if turn { "+" } else { "" };
                let same = m.same.iter().flatten().filter(|_| live);
                let same = same.map(|key| format!("{key}@{}{mark}", m.ts));
                entries
                    .chain(same)
                    .map(|key| vendetta_app_wire::known_key(conversation, &key))
                    .collect::<Vec<_>>()
            })
            .take(limit)
            .collect()
    }

    /// When a chat was last active, as every screen says it: by its messages (`last_active`),
    /// else when it was made.
    pub fn activity(&self, topic: &Topic) -> i64 {
        if let Some(line) = self.line(Some(&topic.id)) {
            let live = self.newest_live(&topic.id, topic.state);
            return live.map_or(line.active_ms, |live| live.ts.max(line.active_ms));
        }
        last_active(self.list(&topic.id)).unwrap_or(topic.created_ms)
    }

    /// What a chat waits on the owner for while its agent is in `state`: its newest open
    /// question, or the permission dialog open longest, so another that opens never takes its
    /// place under a finger, with how many are open. The words beside a chat and the buttons
    /// on its card both come from here, so a button answers only what stands above it. None in
    /// a state that asks nothing.
    pub fn asking(&self, topic: Option<&str>, state: AgentState) -> Option<Asking> {
        let newest = |open: fn(&Message) -> bool| {
            let list = self.list(&key(topic));
            list.iter().rev().find(|message| open(message))
        };
        let shared = topic.and_then(|topic| self.state.topics.get(topic)?.linked());
        let of = |message: &Message, text: Option<String>, row| Asking {
            message: crate::question::takes_answer(message, shared).then(|| message.id.clone()),
            text,
            row,
            whole: message
                .approval
                .as_ref()
                .is_none_or(crate::chat_row::says_all),
        };
        match state {
            AgentState::Approval => {
                let list = self.list(&key(topic));
                let open = |m: &&Message| m.is_open_approval() || m.is_terminal_approval();
                let waiting = list.iter().filter(open).count();
                let text = |m: &Message| {
                    let asks = crate::chat_row::asks(m.approval.as_ref()?)?;
                    Some(crate::chat_row::among(waiting, asks))
                };
                let row = |m: &Message| crate::chat_row::asks_in_row(m.approval.as_ref()?, waiting);
                let here = list.iter().filter(|m| m.is_open_approval());
                let takes = |m: &&Message| crate::question::takes_answer(m, shared);
                Some(match here.clone().find(takes).or(here.clone().next()) {
                    Some(held) => of(held, text(held), row(held)),
                    // One only its terminal answers says what it holds, where its card does;
                    // the chat's last words don't.
                    None => Asking {
                        message: None,
                        text: list.iter().find(open).and_then(text),
                        row: list.iter().find(open).and_then(row),
                        whole: false,
                    },
                })
            }
            AgentState::Question => Some(match newest(Message::is_open_question) {
                Some(asked) => {
                    let text = asked.row_preview(state);
                    of(asked, Some(text.clone()), Some(text))
                }
                None => {
                    let text = self.row_preview(topic, state);
                    Asking {
                        message: None,
                        row: text.clone(),
                        text,
                        whole: false,
                    }
                }
            }),
            _ => None,
        }
    }

    /// What a chat's row says under its title while its agent is in
    /// `state`, from its newest message outside a folded routine run (its
    /// newest at all when it holds only those); none while it has none.
    pub fn row_preview(&self, topic: Option<&str>, state: AgentState) -> Option<String> {
        if let (Some(line), Some(id)) = (self.line(topic), topic) {
            let live = self
                .newest_live(id, state)
                .map(|live| live.row_preview(state));
            let live = live.filter(|said| !said.is_empty());
            return live.or_else(|| line.preview.clone());
        }
        let list = self.list(&key(topic));
        latest(list).or(list.last()).map(|m| m.row_preview(state))
    }

    /// The cards above a chat's composer for messages sent while its agent works (`queued`). While
    /// it starts, the messages it starts with stand in the chat already: only its queue waits.
    pub fn queued(
        &self,
        topic: Option<&str>,
        running: bool,
        delivers_now: bool,
    ) -> crate::queued::Queued {
        let starts = topic
            .and_then(|id| self.state.topics.get(id))
            .is_some_and(|topic| topic.start.is_some());
        crate::queued::cards(
            self.state.queues.get(&key(topic)),
            if starts { &[] } else { self.list(&key(topic)) },
            running,
            delivers_now,
        )
    }

    /// A chat's pinned plan as one bar (`plan_bar`); none while it has no plan or the plan has no steps.
    pub fn plan_bar(&self, topic: Option<&str>) -> Option<crate::plan_bar::PlanBar> {
        self.state
            .progress
            .get(&key(topic))
            .and_then(crate::plan_bar::bar)
    }

    /// When a chat's running turn began, over every message it holds
    /// (`models::turn_start`).
    pub fn turn_start(&self, topic: Option<&str>, started: Option<i64>, seen_ms: i64) -> i64 {
        crate::models::turn_start(self.list(&key(topic)), started, seen_ms)
    }

    /// A message as the chat shows it: a held one, or by `id~index` one of
    /// a running turn's responses (`Message::displayed`).
    pub fn shown(&self, topic: Option<&str>, id: &str) -> Option<Message> {
        let drawn = self.drawn(&key(topic)).iter().find(|m| m.id == id);
        drawn
            .cloned()
            .or_else(|| named(id, |id| self.find(topic, id)))
    }

    /// The prose a shown message reads aloud; with `tool_calls` hidden, a
    /// response without its tool lines, as the chat shows it.
    pub fn spoken_text(&self, topic: Option<&str>, id: &str, tool_calls: bool) -> String {
        let Some(mut message) = self.shown(topic, id) else {
            return String::new();
        };
        if !tool_calls && message.step {
            message.text = crate::markdown::without_tool_calls(&message.text);
        }
        message.spoken_text()
    }

    pub(super) fn update(
        &mut self,
        topic: Option<&str>,
        id: &str,
        change: impl FnOnce(&mut Message),
    ) {
        let k = key(topic);
        let Some(message) = self
            .state
            .messages
            .get_mut(&k)
            .and_then(|l| l.iter_mut().find(|m| m.id == id))
        else {
            return;
        };
        change(message);
        self.changes.chat(&k).updated.insert(id.to_owned());
    }

    /// Changes the owner's copy of a send. One in a chat set aside
    /// (`unclaimed`) changes too, and shows so once a chat claims it.
    pub(super) fn update_local(&mut self, client_id: &str, change: impl FnOnce(&mut Message)) {
        let own =
            |m: &&mut Message| m.client_id.as_deref() == Some(client_id) && m.from == Sender::Owner;
        let shown = self
            .state
            .messages
            .iter_mut()
            .find_map(|(k, list)| Some((k, list.iter_mut().find(own)?)));
        if let Some((k, message)) = shown {
            change(message);
            let id = message.id.clone();
            self.changes
                .messages
                .entry(k.clone())
                .or_default()
                .updated
                .insert(id);
        } else if let Some(message) = self.state.unclaimed.values_mut().flatten().find(own) {
            change(message);
            self.changes.unplaced = true;
        }
    }

    /// Notes that a send is written to the server, the only one that knows its
    /// ID. One that waited for its link may read as not confirmed by then.
    pub fn went_to(&mut self, client_id: &str, now_ms: i64) {
        let device = self.state.device.clone();
        self.update_local(client_id, |m| {
            m.stop_waiting();
            m.due = false;
            m.unheard += 1;
            if m.first_ms.is_none() {
                (m.first_ms, m.device) = (Some(now_ms), device);
            }
        });
        let noted = |m: &Message| {
            let on_its_way = m.delivery == Some(Delivery::Sending)
                || m.delivery == Some(Delivery::Failed) && m.error.as_deref() == Some(UNCONFIRMED);
            !on_its_way || m.went_to.last().is_some_and(|last| last == PAIRED)
        };
        if !self.find_local(client_id).is_some_and(noted) {
            self.update_local(client_id, |m| {
                m.went_to.retain(|to| to != PAIRED);
                m.went_to.push(PAIRED.to_owned());
            });
        }
    }

    /// Fails a send that did not leave this device, saying `why`. One that
    /// went to a server before, unanswered, may have run there: it stays not
    /// confirmed.
    pub fn fail_local(&mut self, client_id: &str, why: &str) {
        self.update_local(client_id, |m| {
            // The server has it: only asking again failed.
            if matches!(m.delivery, Some(Delivery::Queued | Delivery::Delivered)) {
                m.due = false;
                return;
            }
            let why = if m.went_to.is_empty() {
                why
            } else {
                UNCONFIRMED
            };
            m.stop_waiting();
            m.fail(why);
            m.refusal = None;
        });
    }

    /// Keeps where these unanswered sends went, as they leave the chat to go again.
    fn keep_unanswered(&mut self, gone: impl Fn(&Message) -> bool) {
        let gone = self.state.messages.values().flatten().filter(|m| gone(m));
        let went = gone.filter(|m| !m.went_to.is_empty()).filter_map(|m| {
            Some((
                m.client_id.clone()?,
                (m.went_to.clone(), m.first_ms, m.device.clone()),
            ))
        });
        self.unanswered.extend(went);
    }

    /// Inserts or replaces each message in order by ID; owner echoes replace
    /// their local placeholder. Each chat's list is sorted at most once.
    pub fn upsert_all(&mut self, incoming: Vec<Message>) {
        let mut batches: Vec<(String, Vec<Message>)> = Vec::new();
        for message in incoming {
            let k = key(message.topic.as_deref());
            match batches.iter_mut().find(|(b, _)| *b == k) {
                Some((_, batch)) => batch.push(message),
                None => batches.push((k, vec![message])),
            }
        }
        for (k, batch) in batches {
            let mut list = self.state.messages.remove(&k).unwrap_or_default();
            let change = self.changes.messages.entry(k.clone()).or_default();
            // A large batch looks up IDs by hash, built once.
            let hashed = batch.len() >= 16;
            let mut positions: Option<HashMap<String, usize>> = None;
            let mut sorted = true;
            let mut appended: Vec<String> = Vec::new();
            fn position(
                list: &[Message],
                positions: &mut Option<HashMap<String, usize>>,
                hashed: bool,
                id: &str,
            ) -> Option<usize> {
                if !hashed {
                    return list.iter().position(|m| m.id == id);
                }
                positions
                    .get_or_insert_with(|| {
                        list.iter()
                            .enumerate()
                            .map(|(i, m)| (m.id.clone(), i))
                            .collect()
                    })
                    .get(id)
                    .copied()
            }
            let mut batch = batch;
            let (copied, freed) = settle_copies(&mut list, &mut batch);
            batch.extend(freed);
            let before = list.len();
            list.retain(|m| !(m.history && copied.contains(&m.id)));
            let mut removed = list.len() != before;
            for mut message in batch {
                // Nothing to show; an edit that empties a message removes it.
                if message.is_hidden() {
                    if let Some(index) = position(&list, &mut positions, hashed, &message.id) {
                        list.remove(index);
                        positions = None;
                        removed = true;
                    }
                    continue;
                }
                // A live message shows it.
                if message.history && copied.contains(&message.id) {
                    continue;
                }
                if let Some(index) = position(&list, &mut positions, hashed, &message.id) {
                    let previous = &list[index];
                    if message.from == Sender::Owner {
                        message.delivery = delivery(previous, &message);
                        message.reason = reason(previous, &message);
                        message.keep_as(previous);
                    }
                    if sort_key(previous) != sort_key(&message) {
                        sorted = false;
                    }
                    change.updated.insert(message.id.clone());
                    list[index] = message;
                    continue;
                }
                if message.from == Sender::Owner
                    && let Some(client) = message.client_id.clone()
                    && let Some(index) = list.iter().position(|m| {
                        m.client_id.as_deref() == Some(&client) && m.from == Sender::Owner
                    })
                {
                    message.delivery = delivery(&list[index], &message);
                    message.reason = reason(&list[index], &message);
                    if !message.id.starts_with("local-") {
                        message.keep_as(&list[index]);
                    }
                    list.remove(index);
                    positions = None;
                    removed = true;
                }
                if list
                    .last()
                    .is_some_and(|last| sort_key(last) > sort_key(&message))
                {
                    sorted = false;
                }
                if let Some(positions) = positions.as_mut() {
                    positions.insert(message.id.clone(), list.len());
                }
                appended.push(message.id.clone());
                list.push(message);
            }
            if !sorted {
                list.sort_by_key(sort_key);
            }
            // The oldest go, but never one the owner's server has yet to have.
            let untrimmed = list.len();
            let mut over = untrimmed.saturating_sub(MAX_MESSAGES);
            if over > 0 {
                list.retain(|m| {
                    let goes = over > 0;
                    over = over.saturating_sub(1);
                    !goes || m.is_unconfirmed() || m.keeps()
                });
            }
            let trimmed = list.len() != untrimmed;
            if removed || !sorted || trimmed {
                change.reordered = true;
                change.updated.extend(appended);
            } else {
                change.appended.extend(appended);
            }
            if !list.is_empty() {
                self.state.messages.insert(k, list);
            } else if change.updated.is_empty() && change.appended.is_empty() && !change.reordered {
                // Nothing held and nothing changed: no change to report.
                self.changes.messages.remove(&k);
            } else {
                self.changes.chat(&k).reordered = true;
            }
        }
    }

    /// A local placeholder for a message being sent, with the sending fields
    /// of a wire message (`topic`, `ts`, `kind`, `text`, `blobs`, `reply_to`,
    /// `page`, `marks`, `marked`, `spoken`).
    pub fn add_outgoing(&mut self, client_id: &str, outgoing: &Value) -> bool {
        let mut fields = outgoing.as_object().cloned().unwrap_or_default();
        fields.insert("id".into(), format!("local-{client_id}").into());
        fields.insert("from".into(), "owner".into());
        fields.insert("format".into(), "plain".into());
        fields.insert("client_id".into(), client_id.into());
        fields.entry("kind").or_insert("text".into());
        fields.entry("text").or_insert("".into());
        let Some(mut message) = Message::from_json(Value::Object(fields)) else {
            return false;
        };
        message.delivery = Some(Delivery::Sending);
        (message.went_to, message.first_ms, message.device) =
            self.unanswered.remove(client_id).unwrap_or_default();
        // One that waited here and goes keeps its place.
        if let Some(held) = self.find_local(client_id).filter(|m| m.keeps()) {
            if held.delivery != Some(Delivery::Sending) {
                // The server's copy shows it.
                return true;
            }
            message.ts = held.ts;
            message.unsent.clone_from(&held.unsent);
            message.went_to.clone_from(&held.went_to);
            (message.first_ms, message.device) = (held.first_ms, held.device.clone());
        }
        self.upsert_all(vec![message]);
        true
    }

    pub(super) fn confirm_sent(&mut self, client_id: &str, id: &str, outcome: Option<Delivery>) {
        for (k, list) in self.state.messages.iter_mut() {
            let Some(index) = list
                .iter()
                .position(|m| m.client_id.as_deref() == Some(client_id) && m.from == Sender::Owner)
            else {
                continue;
            };
            if list
                .iter()
                .any(|m| m.id == id && m.client_id.as_deref() != Some(client_id))
            {
                return;
            }
            let waited = !sent(&list[index]);
            taken(&mut list[index], id, outcome);
            let at = sort_key(&list[index]);
            list.sort_by_key(sort_key);
            let change = self.changes.messages.entry(k.clone()).or_default();
            change.reordered = true;
            change.updated.insert(id.to_owned());
            let k = k.clone();
            if waited {
                self.early_from(k, at);
            }
            return;
        }
        // In a chat set aside: it shows as taken once a chat claims it.
        self.update_local(client_id, |m| taken(m, id, outcome));
    }

    /// The connection ended, or the app starts. What is kept (`chat/held.rs`) goes at the next one,
    /// and shows that it waits if it was never written, but for those `keep` names: their uploads
    /// go on, and send once they end. Others not answered become failed, as one does that ended too
    /// many connections (`is_given_up`). Returns the client IDs of the failed.
    pub fn fail_unconfirmed_except(&mut self, keep: &[String]) -> Vec<String> {
        let mut failed = Vec::new();
        let judged = self.state.features.send_age;
        let mut fail = |m: &mut Message| {
            let kept = m.client_id.as_ref().is_some_and(|id| keep.contains(id));
            let given_up = m.is_given_up();
            if !kept && !given_up && m.is_due(judged) {
                return false;
            }
            let waits = m.from == Sender::Owner && m.delivery == Some(Delivery::Sending) && !kept;
            if waits && !given_up && m.unsent.is_some() {
                let said = m.is_held().then(|| m.reason.clone());
                m.wait(super::held::AWAY);
                return said != Some(m.reason.clone());
            }
            if waits {
                m.fail(UNCONFIRMED);
                failed.extend(m.client_id.clone());
            }
            waits
        };
        for (k, list) in self.state.messages.iter_mut() {
            for m in list {
                if fail(m) {
                    self.changes
                        .messages
                        .entry(k.clone())
                        .or_default()
                        .updated
                        .insert(m.id.clone());
                }
            }
        }
        for m in self.state.unclaimed.values_mut().flatten() {
            self.changes.unplaced |= fail(m);
        }
        failed
    }

    /// Removes these messages, such as the owner's copy of a send that goes again.
    pub fn remove(&mut self, topic: Option<&str>, ids: &[String]) {
        self.keep_unanswered(|m| ids.contains(&m.id));
        let k = key(topic);
        let Some(list) = self.state.messages.get_mut(&k) else {
            return;
        };
        let before = list.len();
        list.retain(|m| !ids.contains(&m.id));
        if list.len() == before {
            return;
        }
        if list.is_empty() {
            self.state.messages.remove(&k);
        }
        self.changes.chat(&k).reordered = true;
    }

    /// Removes a failed message, or one that waits here, as the owner discarded it or it goes again under its ID.
    pub fn discard(&mut self, client_id: &str) {
        let discarded = |m: &Message| {
            m.client_id.as_deref() == Some(client_id)
                && (m.delivery == Some(Delivery::Failed) || m.is_held())
        };
        for held in self.state.unclaimed.values_mut() {
            let before = held.len();
            held.retain(|m| {
                !(discarded(m) || m.keeps() && m.client_id.as_deref() == Some(client_id))
            });
            self.changes.unplaced |= held.len() != before;
        }
        self.keep_unanswered(|m| m.client_id.as_deref() == Some(client_id));
        let keys: Vec<String> = self.state.messages.keys().cloned().collect();
        for k in keys {
            let list = self.state.messages.get_mut(&k).expect("a held chat");
            let before = list.len();
            list.retain(|m| !discarded(m));
            if list.len() != before {
                if list.is_empty() {
                    self.state.messages.remove(&k);
                }
                self.changes.chat(&k).reordered = true;
            }
        }
    }

    /// Forgets the queued messages a server restart dropped from a chat,
    /// as the owner queued them again or let them go.
    pub fn forget_dropped(&mut self, topic: &str) -> Vec<wire::QueueItem> {
        let items = self.state.dropped.remove(topic).unwrap_or_default();
        if !items.is_empty() {
            self.changes.dropped = true;
        }
        items
    }

    // MARK: Reading

    pub fn read_marker(&self, topic: Option<&str>) -> u64 {
        match topic {
            Some(topic) => self.state.topics.get(topic).map_or(0, |t| t.read),
            None => self.state.root_read,
        }
    }

    pub fn mark_read(&mut self, topic: Option<&str>, upto: u64) {
        match topic {
            Some(topic) => {
                if let Some(current) = self.state.topics.get_mut(topic)
                    && upto > current.read
                {
                    current.read = upto;
                    self.changes.topics.insert(topic.to_owned());
                }
            }
            None => self.state.root_read = self.state.root_read.max(upto),
        }
    }

    /// The marker that would mark everything read, if it is past the current one.
    pub fn unread_upto(&self, topic: Option<&str>) -> Option<u64> {
        let muted = self.is_muted(topic);
        let newest = self
            .list(&key(topic))
            .iter()
            .rev()
            .find(|m| counts(m, muted))?;
        (newest.numeric_id() > self.read_marker(topic)).then(|| newest.numeric_id())
    }

    /// Marks everything read and returns the server marker to send, if it advanced.
    pub fn mark_all_read(&mut self, topic: Option<&str>) -> Option<u64> {
        let upto = self.unread_upto(topic)?;
        self.mark_read(topic, upto);
        // The server says how many are left; none, as far as this device knows.
        if self.line(topic).is_some()
            && let Some(line) = topic.and_then(|topic| self.state.lines.get_mut(topic))
        {
            line.unread = 0;
        }
        Some(upto)
    }

    fn is_muted(&self, topic: Option<&str>) -> bool {
        topic.is_some_and(|t| self.state.topics.get(t).is_some_and(|t| t.muted))
    }

    pub fn unread(&self, topic: Option<&str>) -> usize {
        if let Some(line) = self.line(topic) {
            return line.unread as usize;
        }
        let muted = self.is_muted(topic);
        let read = self.read_marker(topic);
        let mut count = 0;
        // Lists are in ID order: everything before the first read message is read.
        for message in self.list(&key(topic)).iter().rev() {
            let id = message.numeric_id();
            if id > 0 && id <= read {
                break;
            }
            // Progress, a worker's note or a quiet message counts as read.
            if counts(message, muted) && id > read {
                count += 1;
            }
        }
        count
    }

    // MARK: Saving

    /// Everything but the messages, as saved, with the cursor it is current
    /// to: a resumed connection sends only what changed after it, so every
    /// topic field the worker sent is kept. Admin is this device's alone.
    pub fn save_meta(&self) -> String {
        serde_json::to_string(&saved(self.state.clone())).unwrap_or_default()
    }

    /// The same to write out, current to `epoch` and `seq`: what the app's copy of the messages,
    /// taken a moment ago, is current to. What came since comes again, and nothing is missed.
    /// It copies no messages, so the app waits for it no longer than for an event.
    pub fn meta_at(&mut self, epoch: String, seq: u64) -> State {
        let messages = std::mem::take(&mut self.state.messages);
        let state = self.state.clone();
        self.state.messages = messages;
        State {
            epoch,
            seq,
            ..saved(state)
        }
    }

    /// One chat's messages, as saved.
    pub fn save_chat(&self, k: &str) -> String {
        serde_json::to_string(self.list(k)).unwrap_or_default()
    }

    /// One of the owner's messages as it is now, to save apart from its chat; none once it is gone.
    pub fn save_send(&self, client_id: &str) -> Option<String> {
        serde_json::to_string(self.find_send(client_id)?).ok()
    }

    /// Takes a message `save_send` gave, or that it is gone, into the chats loaded. The chat may
    /// have been saved after it: one a server answered, or that went out since, stays as it is.
    pub fn load_send(&mut self, client_id: &str, json: Option<&str>) {
        let known = self.find_send(client_id);
        let taken = known
            .is_some_and(|m| !matches!(m.delivery, Some(Delivery::Sending | Delivery::Failed)));
        let Some(json) = json else {
            if !taken {
                self.update_local(client_id, |m| m.delivery = Some(Delivery::Failed));
                self.discard(client_id);
            }
            return;
        };
        let Ok(mut message) = serde_json::from_str::<Message>(json) else {
            return;
        };
        if taken {
            // Asked after still, it says since when.
            return self.update_local(client_id, |m| {
                if m.keeps() && m.first_ms.is_none() {
                    (m.first_ms, m.device) = (message.first_ms, message.device);
                }
            });
        }
        message.take_marks();
        // A refusal takes back that it went (`send_failed`), and is the later word.
        let refused = message.delivery == Some(Delivery::Failed)
            && message.error.as_deref() != Some(UNCONFIRMED);
        match known.map(|m| !refused && m.went_to.len() > message.went_to.len()) {
            Some(true) => {}
            // Its chat may have a new ID since, which only the chats saved know.
            Some(false) => self.update_local(client_id, |m| {
                message.topic = m.topic.take();
                *m = message;
            }),
            None => self.upsert_all(vec![message]),
        }
    }

    /// Replaces the state held with a saved one; false when it cannot be read
    /// or was saved in another format, and the state starts over.
    pub fn load_meta(&mut self, json: &str) -> bool {
        match serde_json::from_str::<State>(json) {
            Ok(state) if state.format == FORMAT => {
                self.state = state;
                self.changes = Changes::default();
                true
            }
            _ => {
                self.state = State::default();
                false
            }
        }
    }

    /// One saved chat's messages, after `load_meta`; false when it has none. What cannot be read
    /// is the server's to send again: a resumed connection sends only what is new, so the chat
    /// is one with older messages, asked for once it opens.
    pub fn load_chat(&mut self, k: &str, json: &str) -> bool {
        self.take_saved(k, serde_json::from_str(json).ok())
    }

    /// The same of a chat already read; `None` could not be.
    pub fn take_saved(&mut self, k: &str, saved: Option<Vec<Message>>) -> bool {
        match saved {
            None => {
                self.state.older.insert(k.to_owned());
                false
            }
            Some(mut list) if !list.is_empty() => {
                list.retain(|message| !message.is_hidden());
                list.iter_mut().for_each(Message::take_marks);
                self.state.messages.insert(k.to_owned(), list);
                true
            }
            _ => false,
        }
    }
}

/// The state as saved.
fn saved(mut state: State) -> State {
    state.format = FORMAT;
    state.features.admin = false;
    state
}

/// Transcript history and live delivery can carry the same message: the live one shows. The IDs
/// of the entries, of a chat's `list` and of the `batch` that joins it, a live message stands
/// for; each stands for its own alone, the same words said again are another message. And the
/// entries an owner's message took the place of that it no longer stands for.
fn settle_copies(list: &mut [Message], batch: &mut [Message]) -> (HashSet<String>, Vec<Message>) {
    let at: HashMap<&str, usize> = if batch.len() < 16 {
        HashMap::new()
    } else {
        let list = list.iter().enumerate();
        list.map(|(at, m)| (m.id.as_str(), at)).collect()
    };
    let hashed = batch.len() >= 16;
    let held = |id: &str| match hashed {
        true => at.get(id).copied(),
        false => list.iter().position(|m| m.id == id),
    };
    // A message being sent has no ID of the server's yet.
    let sending = |m: &Message| {
        let client = m.client_id.as_ref().filter(|_| m.from == Sender::Owner)?;
        let sent =
            |held: &Message| held.from == Sender::Owner && held.client_id.as_ref() == Some(client);
        list.iter().rposition(sent)
    };
    // What each live message of the batch stood for as it was held.
    let before = batch.iter().map(|m| held(&m.id).or_else(|| sending(m)));
    let before: Vec<Option<usize>> = before.collect();
    drop(at);
    let mut replaced = HashSet::new();
    for (message, before) in batch.iter_mut().zip(&before) {
        if message.history {
            continue;
        }
        if let Some(before) = *before {
            replaced.insert(before);
            message.copies = list[before].copies.clone();
            message.entry = list[before].entry.take();
        }
        if let Some(entry) = &message.copy_of
            && !message.copies.has(entry)
        {
            let same = message.same.clone().unwrap_or_default();
            // A turn stands for more than its last; the server knows an owner's better.
            if message.from == Sender::Owner {
                message.copies = Copies::default();
            }
            message.copies.add(&same, entry);
        }
    }
    // One that was refused is in no transcript.
    let live = |m: &Message| !m.history && !m.is_hidden() && m.delivery != Some(Delivery::Rejected);
    let mut lives: Vec<(bool, usize)> = Vec::new();
    // Without an entry to judge, what is held live has no part in it.
    let entries = batch.iter().any(|m| m.history);
    let held = list.iter().enumerate().filter(|_| entries);
    lives.extend(
        held.filter(|(at, m)| live(m) && !replaced.contains(at))
            .map(|(at, _)| (false, at)),
    );
    let first = lives.len();
    let brought = batch.iter().enumerate();
    lives.extend(brought.filter(|(_, m)| live(m)).map(|(at, _)| (true, at)));
    let message = |(brought, at): (bool, usize)| match brought {
        true => &batch[at],
        false => &list[at],
    };
    let mut copies: Vec<Copies> = lives.iter().map(|m| message(*m).copies.clone()).collect();
    let mut copied: HashSet<String> = copies
        .iter()
        .flat_map(Copies::ids)
        .map(str::to_owned)
        .collect();
    let shown: Vec<Shown> = lives.iter().map(|m| shown(message(*m))).collect();
    // An entry held as it comes was judged when it came.
    let fresh = |(m, before): (&Message, &Option<usize>)| {
        m.history
            && !m.is_hidden()
            && !copied.contains(&m.id)
            && before.is_none_or(|before| list[before].same != m.same)
    };
    let judge = |entries: Vec<&Message>, live: &[Shown], copies: &mut [Copies], early| {
        let shown: Vec<Shown> = entries.iter().map(|m| self::shown(m)).collect();
        let paired = pair(&shown, live, copies, early);
        let paired = entries.iter().zip(paired);
        paired
            .filter_map(|(m, live)| live.map(|_| m.id.clone()))
            .collect::<Vec<String>>()
    };
    let entries = batch.iter().zip(&before).filter(|m| fresh(*m));
    let entries = entries.map(|(m, _)| m).collect();
    let mut found = judge(entries, &shown, &mut copies, EARLY_MS);
    // Those held already, against what the batch brings: a prompt sent now is none of them.
    if first < lives.len() {
        let entries = list
            .iter()
            .filter(|m| m.history && m.same.is_some() && !copied.contains(&m.id))
            .collect();
        found.extend(judge(entries, &shown[first..], &mut copies[first..], 0));
    }
    copied.extend(found);
    for ((brought, at), copies) in lives.into_iter().zip(copies) {
        match brought {
            true => batch[at].copies = copies,
            false => list[at].copies = copies,
        }
    }
    let freed = keep_entries(list, batch, &copied);
    (copied, freed)
}

/// Each of the owner's messages keeps the entry it takes the place of (`copied`); those it no
/// longer stands for.
fn keep_entries(
    list: &mut [Message],
    batch: &mut [Message],
    copied: &HashSet<String>,
) -> Vec<Message> {
    let own = |m: &Message| m.from == Sender::Owner;
    let all = || list.iter().chain(batch.iter());
    let taken = all().filter(|m| m.history && own(m) && copied.contains(&m.id));
    let mut taken: HashMap<String, Message> = taken.map(|m| (m.id.clone(), m.clone())).collect();
    let mut freed = Vec::new();
    for message in list.iter_mut().chain(batch.iter_mut()) {
        if message.history || !own(message) {
            continue;
        }
        if let Some(entry) = message
            .entry
            .take_if(|entry| !message.copies.has(&entry.id))
        {
            freed.push(*entry);
        }
        if !taken.is_empty()
            && let Some(id) = message.copies.ids().next()
            && let Some(entry) = taken.remove(id)
        {
            message.entry = Some(Box::new(entry));
        }
    }
    let held = |id: &str| list.iter().chain(batch.iter()).any(|m| m.id == id);
    freed.retain(|entry| !copied.contains(&entry.id) && !held(&entry.id));
    for entry in &mut freed {
        // Its words are another's too, which is not to be taken for it again.
        entry.same = None;
    }
    freed
}

fn shown(message: &Message) -> Shown<'_> {
    Shown {
        id: &message.id,
        from: message.from,
        format: message.format,
        ts: message.ts,
        same: message.same.as_deref().unwrap_or_default(),
    }
}

/// Messages moved to the chat `to`.
pub(super) fn retopic(messages: Vec<Message>, to: &str) -> impl Iterator<Item = Message> + '_ {
    messages.into_iter().map(move |mut message| {
        message.topic = Some(to.to_owned());
        message
    })
}

/// Vendetta took a send as message `id`, whatever this device last feared.
fn taken(message: &mut Message, id: &str, outcome: Option<Delivery>) {
    message.stop_waiting();
    if message.id.starts_with("local-") {
        message.id = id.to_owned();
    }
    message.went_to.clear();
    if message.delivery == Some(Delivery::Failed) {
        message.delivery = Some(Delivery::Queued);
        message.error = None;
    } else {
        message.delivery = later(message.delivery, Some(Delivery::Queued));
    }
    message.delivery = later(message.delivery, outcome);
    (message.due, message.unheard) = (false, 0);
    message.let_go();
}
