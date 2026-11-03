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
    delivery: Receipt,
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
            .map(|listed| (listed.prompt.as_str(), listed.delivery))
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
}
