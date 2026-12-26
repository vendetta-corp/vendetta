//! Read receipts for the owner's prompts. The worker tracks what became of
//! each prompt it accepted (waiting, read, dropped); the router remembers which
//! owner message each one was, in memory only, ids and no text, and hands each
//! change to its transport once. A dropped prompt is never sent again: the
//! owner is told, and may.

use super::{AgentState, Capability, Incoming, Pending, Router};
use crate::app_wire::Receipt;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use vendetta_protocol::Destination;

/// Owner prompts followed at once; the oldest past this is forgotten.
const MAX_TRACKED: usize = 256;
/// Prompts one turn joins at most: what Claude's Mod holds (`MAX_HELD`).
const MAX_JOINED: usize = 16;
/// Blank lines past which a turn is not looked through for joined prompts.
const MAX_BLANKS: usize = 128;
/// How long until a worker or sandbox that did not answer is asked again, when
/// nothing says sooner that it is back.
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);
pub const DROPPED: &str = "Not delivered: the agent dropped it. Send it again to retry.";

#[derive(Default)]
pub struct Receipts {
    /// Each waiting prompt by the worker's id: its owner message, the order
    /// it was sent in, and its delivery as last shown.
    tracked: HashMap<String, Tracked>,
    sent: u64,
    /// The worker reported a change since the last read.
    #[cfg(feature = "testing")]
    pub due: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) due: bool,
    /// When a worker or sandbox last did not say what became of a prompt.
    unanswered: Option<Instant>,
    /// This person's display name, as `people` last said, and when.
    me: Option<(String, std::time::Instant)>,
}

struct Tracked {
    destination: Destination,
    message: String,
    sent: u64,
    /// Cancel is offered on its owner message.
    cancellable: bool,
}

#[derive(Deserialize)]
pub struct Listed {
    prompt: String,
    /// Absent for a prompt whose delivery the worker does not follow.
    #[serde(default)]
    delivery: Option<Receipt>,
    #[serde(default)]
    conversation_key: String,
    #[serde(default)]
    origin: Option<ListedOrigin>,
    #[serde(default)]
    text_hash: String,
    /// While it waits, the worker can still keep it from the agent.
    #[serde(default)]
    cancellable: bool,
}

#[derive(Deserialize)]
struct ListedOrigin {
    kind: String,
    #[serde(default)]
    conversation_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    via: Option<Value>,
}

impl ListedOrigin {
    /// Someone other than the owner; `None` for the owner, or a kind this
    /// router does not know.
    fn sender(&self) -> Option<crate::PromptOrigin> {
        use crate::app_wire::OriginKind;
        let kind = match self.kind.as_str() {
            "agent" => OriginKind::Agent,
            "worker" => OriginKind::Worker,
            "schedule" => OriginKind::Schedule,
            "dictation" => OriginKind::Dictation,
            "person" => OriginKind::Person,
            "plugin" => OriginKind::Plugin,
            _ => return None,
        };
        Some(crate::PromptOrigin {
            kind,
            name: self.name.clone().filter(|name| !name.trim().is_empty()),
            conversation_key: self.conversation_key.clone(),
            via: (kind == OriginKind::Person)
                .then(|| serde_json::from_value(self.via.clone()?).ok())
                .flatten(),
        })
    }
}

/// A history entry's origin, as the worker names it from the prompt's text.
pub(crate) fn history_origin<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::PromptOrigin>, D::Error> {
    Ok(Option::<ListedOrigin>::deserialize(deserializer)?
        .as_ref()
        .and_then(ListedOrigin::sender))
}

/// Who a shared conversation's sender line names, as this person sees it:
/// another person, or one of this person's own agents; `None` for this
/// person's own prompt, which stays theirs.
fn line_origin(
    sender: vendetta_protocol::sharing::Sender,
    me: Option<&str>,
) -> Option<crate::PromptOrigin> {
    use crate::app_wire::{OriginKind, OriginVia, OriginViaKind};
    if me == Some(sender.name.as_str()) {
        return sender.agent.map(|agent| crate::PromptOrigin {
            kind: OriginKind::Agent,
            name: Some(agent),
            conversation_key: None,
            via: None,
        });
    }
    Some(crate::PromptOrigin {
        kind: OriginKind::Person,
        via: sender.agent.as_ref().map(|agent| OriginVia {
            kind: OriginViaKind::Agent,
            name: Some(agent.clone()),
        }),
        name: Some(sender.name),
        conversation_key: None,
    })
}

/// Why Cancel did nothing, by `cancel_prompt`'s `reason`.
fn not_withdrawn(reason: &str) -> &'static str {
    match reason {
        "read" | "delivered" => "It already went to the agent.",
        "cancelled" => "It was already cancelled.",
        "dropped" => "It is not waiting any more: the agent dropped it.",
        "gone" => "The agent it waited for has ended.",
        "not_cancellable" => "It waits in the agent's own input, and Vendetta can't take it back.",
        _ => "Vendetta no longer knows what became of it, so it could not cancel it.",
    }
}

/// How long this person's display name is kept before it is read again.
const ME_FOR: std::time::Duration = std::time::Duration::from_secs(60);

impl Router {
    /// The worker's id of the prompt the owner's message holds, while it waits.
    pub(super) fn waiting_prompt(&self, destination: &Destination, message: &str) -> Option<&str> {
        self.receipts
            .tracked
            .iter()
            .find(|(_, tracked)| tracked.destination == *destination && tracked.message == message)
            .map(|(prompt, _)| prompt.as_str())
    }

    /// Send now on an owner's waiting message: its agent's running turn stops,
    /// and the prompts waiting for it go at once, as its next turn. Only for a
    /// prompt the worker took and the agent has not read, and a harness whose
    /// interrupt sends them (`delivers_now`); the rest of the chat's queue is
    /// untouched.
    pub(super) fn send_now(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing Send now press")?;
        let Some(prompt) = self
            .waiting_prompt(&update.destination, &callback.message_id)
            .map(str::to_owned)
        else {
            self.callback_refusal(update, "That message is no longer waiting.");
            return Ok(());
        };
        let Some(index) = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(&update.destination) && !topic.deleted
        }) else {
            self.callback_refusal(update, "That chat has no agent now.");
            return Ok(());
        };
        let key = self.state.topics[index].conversation_key.clone();
        let agent = match self.target(&key, false) {
            Ok(agent) => agent,
            Err(_) => {
                self.callback_refusal(update, "The agent is not reachable. Nothing was sent.");
                return Ok(());
            }
        };
        if !self.has(agent.provider.as_str(), Capability::DeliversNow) {
            self.callback_refusal(
                update,
                "This agent takes it at its next step; it cannot be sent sooner.",
            );
            return Ok(());
        }
        if agent.state != AgentState::Running || agent.question_pending {
            self.callback_notice(
                update,
                "The agent is not mid-turn; your message goes as soon as it can.",
            );
            return Ok(());
        }
        // A new press supersedes an uncertain interrupt; its own replay never repeats it.
        let superseded = match self.state.topics[index].pending {
            None => true,
            Some(Pending::Interrupt { sequence }) => sequence != update.sequence,
            Some(_) => false,
        };
        if !superseded {
            self.callback_refusal(
                update,
                "An earlier action on this agent is unresolved. Nothing was sent.",
            );
            return Ok(());
        }
        use vendetta_protocol::InputBlockReason;
        match self.interrupt_turn(index, update.sequence, &agent, Some(&prompt)) {
            Ok(()) => self.callback_notice(update, "Stopping the turn: your message goes next."),
            // It joined the turn between the press and the interrupt: stopping
            // that turn would leave it unanswered.
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::Taken) => self
                .callback_notice(
                    update,
                    "The agent already has your message in this turn; it goes on with it.",
                ),
            // An earlier one joined this turn: stopping it would leave that
            // one unanswered, so this one waits for the turn's end.
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::AfterTurn) => self
                .callback_notice(
                    update,
                    "This turn already took an earlier message; this one goes when it ends.",
                ),
            Err(error) => self.callback_refusal(
                update,
                &match error.downcast_ref::<InputBlockReason>() {
                    Some(why) => {
                        format!("{} Your message still waits.", super::not_interrupted(*why))
                    }
                    None => {
                        "Vendetta could not confirm the turn stopped. Your message still waits."
                            .to_owned()
                    }
                },
            ),
        }
        Ok(())
    }

    /// Cancel on an owner's waiting message: one this router holds (behind a
    /// question, or a resumed agent's first prompt) leaves its queue; one the
    /// worker holds for its agent is withdrawn there. Never sent after; one
    /// the agent already has stays as it went.
    pub(super) fn cancel_waiting(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing Cancel press")?;
        let message = callback.message_id.clone();
        if self.cancel_held(&update.destination, &message)? {
            let _ = self.effect()?.input_delivery(
                &update.destination,
                &message,
                Some(Receipt::Cancelled),
            );
            self.callback_notice(update, "Cancelled. It will not be sent.");
            return Ok(());
        }
        let Some(prompt) = self
            .waiting_prompt(&update.destination, &message)
            .map(str::to_owned)
        else {
            self.callback_notice(update, "That message is no longer waiting.");
            return Ok(());
        };
        match self.call("cancel_prompt", json!({"prompt": prompt})) {
            Ok(reply) if reply["cancelled"] == true => {
                self.receipts.tracked.remove(&prompt);
                let _ = self.effect()?.input_delivery(
                    &update.destination,
                    &message,
                    Some(Receipt::Cancelled),
                );
                self.callback_notice(update, "Cancelled. It will not be sent.");
            }
            Ok(reply) => {
                // Its fate shows as the worker reports it.
                self.receipts.due = true;
                self.callback_notice(
                    update,
                    not_withdrawn(reply["reason"].as_str().unwrap_or_default()),
                );
            }
            Err(_) => {
                self.receipts.due = true;
                self.callback_notice(
                    update,
                    "Vendetta could not cancel it. It shows here if it still goes.",
                );
            }
        }
        Ok(())
    }

    /// Follows an accepted prompt whose receipt names it, showing its first
    /// delivery on the owner's message.
    pub(super) fn follow_prompt(
        &mut self,
        destination: &Destination,
        message: &str,
        receipt: &Value,
    ) {
        let (Some(prompt), Ok(delivery)) = (
            receipt["prompt"].as_str(),
            serde_json::from_value::<Receipt>(receipt["delivery"].clone()),
        ) else {
            return;
        };
        if self.commit_or_skip() {
            let _ =
                self.transport
                    .unrecorded()
                    .input_delivery(destination, message, Some(delivery));
        }
        if delivery != Receipt::Waiting {
            return;
        }
        if self.receipts.tracked.len() >= MAX_TRACKED
            && let Some(oldest) = self
                .receipts
                .tracked
                .iter()
                .min_by_key(|(_, tracked)| tracked.sent)
                .map(|(prompt, _)| prompt.clone())
        {
            self.receipts.tracked.remove(&oldest);
        }
        self.receipts.sent += 1;
        self.receipts.tracked.insert(
            prompt.to_owned(),
            Tracked {
                destination: destination.clone(),
                message: message.to_owned(),
                sent: self.receipts.sent,
                cancellable: false,
            },
        );
        // It may have been read before this router followed it.
        self.receipts.due = true;
    }

    /// Rereads the prompts followed after a worker reports a change and shows
    /// each waiting prompt's fate once. A prompt no longer listed (its worker
    /// restarted) reads unknown, never read; one whose worker did not answer
    /// waits on. A dropped one is marked on the owner's message; a transport
    /// that shows no delivery says so in its chat instead. A failed read is
    /// retried on the next tick; a display never is.
    pub(super) fn deliver_receipts(&mut self) {
        let again = self
            .receipts
            .unanswered
            .is_some_and(|at| at.elapsed() >= vendetta_protocol::deadline("ASK_AGAIN", ASK_AGAIN));
        if self.receipts.tracked.is_empty() || !(self.receipts.due || again) {
            return;
        }
        self.receipts.due = false;
        self.receipts.unanswered = None;
        let followed: Vec<&String> = self.receipts.tracked.keys().collect();
        let asked = json!({"prompts": followed});
        let answer = self.call("prompts", asked).and_then(|value| {
            Ok((
                serde_json::from_value::<Vec<Listed>>(value["prompts"].clone())?,
                serde_json::from_value::<Option<HashSet<String>>>(value["unanswered"].clone())?,
            ))
        });
        let (listed, unanswered) = match answer {
            Ok((listed, unanswered)) => (listed, unanswered.unwrap_or_default()),
            Err(_) => {
                self.receipts.due = true;
                return;
            }
        };
        if !unanswered.is_empty() {
            self.receipts.unanswered = Some(Instant::now());
        }
        let deliveries: HashMap<&str, Receipt> = listed
            .iter()
            .filter_map(|listed| Some((listed.prompt.as_str(), listed.delivery?)))
            .collect();
        // Cancel goes on each waiting one the worker can still keep from its agent.
        for listed in listed
            .iter()
            .filter(|listed| listed.cancellable && listed.delivery == Some(Receipt::Waiting))
        {
            if self
                .receipts
                .tracked
                .get(&listed.prompt)
                .is_some_and(|tracked| !tracked.cancellable)
                && self.commit_or_skip()
                && let Some(tracked) = self.receipts.tracked.get_mut(&listed.prompt)
            {
                tracked.cancellable = self
                    .transport
                    .unrecorded()
                    .input_cancellable(&tracked.destination, &tracked.message)
                    .unwrap_or(false);
            }
        }
        let mut settled: Vec<(u64, String, Option<Receipt>)> = self
            .receipts
            .tracked
            .iter()
            .filter(|(prompt, _)| !unanswered.contains(*prompt))
            .filter_map(|(prompt, tracked)| match deliveries.get(prompt.as_str()) {
                Some(Receipt::Waiting) => None,
                delivery => Some((tracked.sent, prompt.clone(), delivery.copied())),
            })
            .collect();
        settled.sort_by_key(|(sent, _, _)| *sent);
        for (_, prompt, delivery) in settled {
            let Some(tracked) = self.receipts.tracked.remove(&prompt) else {
                continue;
            };
            let shown = self.commit_or_skip()
                && self
                    .transport
                    .unrecorded()
                    .input_delivery(&tracked.destination, &tracked.message, delivery)
                    .unwrap_or(false);
            if delivery == Some(Receipt::Dropped) && !shown {
                if self.transport.capabilities().owner_chat && self.commit_or_skip() {
                    let _ = self.transport.unrecorded().acknowledge_input(
                        &tracked.destination,
                        &tracked.message,
                        crate::InputOutcome::Rejected,
                    );
                }
                let _ = self.notice(&tracked.destination, DROPPED);
            }
        }
    }

    /// Marks the prompts in `entries` someone else sent in the owner's place
    /// (another agent, Vendetta, a schedule, dictation), as the worker lists
    /// them by conversation and the hash of their text. A prompt the worker
    /// no longer lists, or a failed read, stays the owner's. A turn that
    /// joined listed prompts is first parted into them.
    pub(super) fn label_prompts(
        &mut self,
        conversation_key: &str,
        entries: &mut Vec<crate::HistoryEntry>,
    ) {
        if !entries.iter().any(|entry| entry.owner) {
            return;
        }
        let listed = self
            .call("prompts", json!({"conversation_key": conversation_key}))
            .unwrap_or_default();
        self.label_listed(conversation_key, entries, listed);
    }

    /// [`Self::label_prompts`] by what `prompts` answered.
    pub(super) fn label_listed(
        &mut self,
        conversation_key: &str,
        entries: &mut Vec<crate::HistoryEntry>,
        mut listed: Value,
    ) {
        let listed: Vec<Listed> =
            serde_json::from_value(listed["prompts"].take()).unwrap_or_default();
        part_joined(entries, conversation_key, &listed);
        // A shared conversation's prompts begin with the worker's sender
        // line: it names who sent each, and people never see it.
        let lined = entries.iter().any(|entry| {
            entry.owner && vendetta_protocol::sharing::read_sender(&entry.text).is_some()
        });
        let me = lined.then(|| self.my_display_name()).flatten();
        // Which entries a sender line named: the line, not a listing found by
        // its text, says which person sent it.
        let mut named = vec![false; entries.len()];
        // The worker's listing names each by its whole text.
        let hashes: Vec<String> = entries
            .iter()
            .map(|entry| vendetta_protocol::reference::prompt_hash(&entry.text))
            .collect();
        for (entry, named) in entries.iter_mut().zip(&mut named) {
            if !entry.owner {
                continue;
            }
            if let Some((sender, rest)) = vendetta_protocol::sharing::read_sender(&entry.text) {
                let rest = rest.to_owned();
                // One of the worker's own lines after it says who sent it.
                if entry.origin.is_none() {
                    entry.origin = line_origin(sender, me.as_deref());
                }
                entry.text = rest;
                *named = true;
            }
        }
        for ((entry, named), hash) in entries.iter_mut().zip(named).zip(hashes) {
            if !entry.owner || named && entry.origin.is_some() {
                continue;
            }
            // The newest first: the latest prompt with this text says who sent it.
            let found = listed.iter().find(|listed| {
                listed.conversation_key == conversation_key && listed.text_hash == hash
            });
            // A sender line says more than an owner's listing does: one that
            // names this person is never another person's prompt in the same words.
            if let Some(origin) = found
                .and_then(|listed| listed.origin.as_ref())
                .and_then(ListedOrigin::sender)
                .filter(|origin| !named || origin.kind != crate::app_wire::OriginKind::Person)
            {
                entry.origin = Some(origin);
            }
        }
    }

    /// This person's display name, read from `people` at most once a minute.
    fn my_display_name(&mut self) -> Option<String> {
        if let Some((name, at)) = &self.receipts.me
            && at.elapsed() < ME_FOR
        {
            return Some(name.clone());
        }
        let name = self
            .call("people", json!({}))
            .ok()?
            .get("me")?
            .get("display_name")?
            .as_str()?
            .to_owned();
        self.receipts.me = Some((name.clone(), std::time::Instant::now()));
        Some(name)
    }
}

/// Claude's Mod submits the prompts it held as one, a blank line between
/// them: each such turn in `entries` becomes its prompts again, so a chat
/// knows the ones it sent.
fn part_joined(entries: &mut Vec<crate::HistoryEntry>, conversation_key: &str, listed: &[Listed]) {
    // One cancelled or dropped never reached the agent.
    let sent: HashSet<&str> = listed
        .iter()
        .filter(|listed| {
            listed.conversation_key == conversation_key
                && !matches!(listed.delivery, Some(Receipt::Cancelled | Receipt::Dropped))
        })
        .map(|listed| listed.text_hash.as_str())
        .collect();
    if sent.is_empty() {
        return;
    }
    let mut parted = Vec::with_capacity(entries.len());
    for entry in entries.drain(..) {
        let Some(prompts) = (entry.owner && !entry.response)
            .then(|| joined_prompts(&entry.text, &sent))
            .flatten()
        else {
            parted.push(entry);
            continue;
        };
        // A chat's history id is the time and the key modulo 500: each part
        // gets its own, in the order sent, the first the turn's, so a later
        // read of it unparted adds nothing.
        for (at, text) in (entry.key % 500..).zip(prompts) {
            parted.push(crate::HistoryEntry {
                key: at % 500,
                ts_ms: entry.ts_ms.saturating_add((at / 500) as i64),
                text: text.to_owned(),
                // Who sent each is its own first line's to say.
                origin: vendetta_protocol::prompt_lines::read(text)
                    .and_then(|origin| serde_json::to_value(origin).ok())
                    .and_then(|origin| history_origin(origin).ok().flatten()),
                ..entry.clone()
            });
        }
    }
    *entries = parted;
}

/// The two or more prompts of `sent` (by hash) that `text` joined, the fewest
/// that make it; `None` for one that is sent as it is, or holds anything else.
fn joined_prompts<'a>(text: &'a str, sent: &HashSet<&str>) -> Option<Vec<&'a str>> {
    let listed =
        |part: &str| sent.contains(vendetta_protocol::reference::prompt_hash(part).as_str());
    let blanks: Vec<usize> = text
        .as_bytes()
        .windows(2)
        .enumerate()
        .filter_map(|(at, pair)| (pair == b"\n\n").then_some(at))
        .take(MAX_BLANKS + 1)
        .collect();
    if blanks.is_empty() || blanks.len() > MAX_BLANKS || listed(text) {
        return None;
    }
    // Where a next prompt may start, with the parts that led there; breadth
    // first, so the first way to the end takes the fewest.
    let mut ways: Vec<(usize, Vec<&str>)> = vec![(0, Vec::new())];
    let mut reached = HashSet::new();
    let mut next = 0;
    while let Some((start, parts)) = ways.get(next).cloned() {
        next += 1;
        if !parts.is_empty() && listed(&text[start..]) {
            return Some([parts, vec![text[start..].trim()]].concat());
        }
        // One more here leaves room for the last.
        if parts.len() + 2 > MAX_JOINED {
            continue;
        }
        for &end in blanks.iter().filter(|&&end| end > start) {
            if !reached.contains(&(end + 2)) && listed(&text[start..end]) {
                reached.insert(end + 2);
                ways.push((
                    end + 2,
                    [parts.clone(), vec![text[start..end].trim()]].concat(),
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod joined_tests {
    use super::*;

    #[test]
    fn a_joined_turn_parts_into_the_prompts_sent() {
        let hash = vendetta_protocol::reference::prompt_hash;
        let parts = |text: &str, sent: &[&str]| -> Option<Vec<String>> {
            let hashes: Vec<String> = sent.iter().map(|sent| hash(sent)).collect();
            let sent = hashes.iter().map(String::as_str).collect();
            joined_prompts(text, &sent).map(|parts| parts.into_iter().map(str::to_owned).collect())
        };
        let two = ["one", "two"];
        assert_eq!(parts("one\n\ntwo", &two).unwrap(), two);
        assert_eq!(parts("two\n\ntwo", &two).unwrap(), ["two", "two"]);
        // A prompt's own blank lines and trailing ones are its own.
        let own = ["a\n\nb", "c\n", "d"];
        assert_eq!(
            parts("a\n\nb\n\nc\n\n\nd", &own).unwrap(),
            ["a\n\nb", "c", "d"]
        );
        // A turn sent as it is, or holding what was never sent, stays whole.
        assert!(parts("one\n\ntwo", &["one\n\ntwo", "one", "two"]).is_none());
        assert!(parts("one\n\ntyped", &two).is_none());
        assert!(parts("one\ntwo", &two).is_none());
        assert!(parts("one", &two).is_none());
        let held = vec!["x"; MAX_JOINED];
        assert_eq!(parts(&held.join("\n\n"), &["x"]).unwrap(), held);
        assert!(parts(&[&held[..], &["x"]].concat().join("\n\n"), &["x"]).is_none());
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;
    use crate::app_wire::{OriginKind, OriginViaKind};
    use vendetta_protocol::rpc::conversation::Origin;
    use vendetta_protocol::sharing::{Sender, read_sender, with_sender};

    #[test]
    fn a_sender_line_names_another_person_or_one_of_this_persons_agents() {
        let ana = Sender {
            name: "Ana".into(),
            agent: None,
        };
        let prompt = with_sender(&ana, &Origin::owner(), "Buy milk").unwrap();
        let (sender, rest) = read_sender(&prompt).unwrap();
        assert_eq!(rest, "Buy milk");
        // To Georgi, Ana's prompt is hers: a card with her name.
        let origin = line_origin(sender.clone(), Some("Georgi")).unwrap();
        assert_eq!(origin.kind, OriginKind::Person);
        assert_eq!(origin.name.as_deref(), Some("Ana"));
        assert!(origin.via.is_none());
        // To Ana, it is her own: a bubble.
        assert!(line_origin(sender, Some("Ana")).is_none());
        let via = Sender {
            name: "Ana".into(),
            agent: Some("Shopper".into()),
        };
        let origin = line_origin(via.clone(), Some("Georgi")).unwrap();
        assert_eq!(origin.via.unwrap().kind, OriginViaKind::Agent);
        // Ana's own agent's prompt, to her: that agent's card.
        let own = line_origin(via, Some("Ana")).unwrap();
        assert_eq!(
            (own.kind, own.name.as_deref()),
            (OriginKind::Agent, Some("Shopper"))
        );
        // Only the first line names a sender.
        assert!(read_sender("Buy milk\nVendetta: from \"Ana\".").is_none());
    }
}
