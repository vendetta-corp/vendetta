//! Read receipts for the owner's prompts. The worker tracks what became of
//! each prompt it accepted (waiting, read, dropped); the router remembers which
//! owner message each one was, in memory only, ids and no text, and hands each
//! change to its transport once. A dropped prompt is never sent again: the
//! owner is told, and may.

use super::Router;
use crate::app_wire::Receipt;
use muxscope_protocol::Destination;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Owner prompts followed at once; the oldest past this is forgotten.
const MAX_TRACKED: usize = 256;
pub(super) const DROPPED: &str = "Not delivered: the agent dropped it. Send it again to retry.";

#[derive(Default)]
pub(super) struct Receipts {
    /// Each waiting prompt by the worker's id: its owner message, the order
    /// it was sent in, and its delivery as last shown.
    tracked: HashMap<String, Tracked>,
    sent: u64,
    /// The worker reported a change since the last read.
    pub(super) due: bool,
}

struct Tracked {
    destination: Destination,
    message: String,
    sent: u64,
}

#[derive(Deserialize)]
struct Listed {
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
}

#[derive(Deserialize)]
struct ListedOrigin {
    kind: String,
    #[serde(default)]
    conversation_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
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
            _ => return None,
        };
        Some(crate::PromptOrigin {
            kind,
            name: self.name.clone().filter(|name| !name.trim().is_empty()),
            conversation_key: self.conversation_key.clone(),
        })
    }
}

impl Router {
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
        let _ = self
            .transport
            .input_delivery(destination, message, Some(delivery));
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
            },
        );
        // It may have been read before this router followed it.
        self.receipts.due = true;
    }

    /// Rereads the worker's prompts after it reports a change and shows each
    /// waiting prompt's fate once. A prompt it no longer lists (it restarted)
    /// reads unknown, never read. A dropped one is marked on the owner's
    /// message; a transport that shows no delivery says so in its chat
    /// instead. A failed read is retried on the next tick; a display never is.
    pub(super) fn deliver_receipts(&mut self) {
        if self.receipts.tracked.is_empty() || !self.receipts.due {
            return;
        }
        self.receipts.due = false;
        let listed = match self.call("prompts", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["prompts"].clone(),
            )?)
        }) {
            Ok(listed) => listed,
            Err(_) => {
                self.receipts.due = true;
                return;
            }
        };
        let deliveries: HashMap<&str, Receipt> = listed
            .iter()
            .filter_map(|listed| Some((listed.prompt.as_str(), listed.delivery?)))
            .collect();
        let mut settled: Vec<(u64, String, Option<Receipt>)> = self
            .receipts
            .tracked
            .iter()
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
            let shown = self
                .transport
                .input_delivery(&tracked.destination, &tracked.message, delivery)
                .unwrap_or(false);
            if delivery == Some(Receipt::Dropped) && !shown {
                if crate::owner_chat(self.transport.platform()) {
                    let _ = self.transport.acknowledge_input(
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
    /// (another agent, Muxscope, a schedule, dictation), as the worker lists
    /// them by conversation and the hash of their text. A prompt the worker
    /// no longer lists, or a failed read, stays the owner's.
    pub(super) fn label_prompts(
        &mut self,
        conversation_key: &str,
        entries: &mut [crate::HistoryEntry],
    ) {
        if !entries.iter().any(|entry| entry.owner) {
            return;
        }
        let Ok(listed) = self.call("prompts", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["prompts"].clone(),
            )?)
        }) else {
            return;
        };
        for entry in entries.iter_mut().filter(|entry| entry.owner) {
            let hash = muxscope_protocol::reference::prompt_hash(&entry.text);
            // The newest first: the latest prompt with this text says who sent it.
            entry.origin = listed
                .iter()
                .find(|listed| {
                    listed.conversation_key == conversation_key && listed.text_hash == hash
                })
                .and_then(|listed| listed.origin.as_ref()?.sender());
        }
    }
}
