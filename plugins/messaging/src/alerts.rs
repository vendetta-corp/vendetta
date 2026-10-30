//! Agents' alerts. The worker fires them; each router hands every alert fired
//! since it started to its transport once, in the chat of the conversation
//! that set it, or the root chat.

use super::Router;
use crate::app_wire::AlertSound;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Alerts {
    /// The fired alerts the worker listed at the last read; `None` until the
    /// baseline read, which delivers nothing.
    seen: Option<HashSet<u64>>,
    /// The worker reported a fired alert since the last read.
    pub(super) due: bool,
}

#[derive(Deserialize)]
struct Fired {
    id: u64,
    text: String,
    #[serde(default)]
    sound: AlertSound,
    #[serde(default)]
    conversation_key: Option<String>,
}

impl Router {
    /// Reads the fired alerts after the worker reports one and hands each new
    /// one to the transport, oldest first. The first read is a baseline, so
    /// nothing fired before this router started is replayed. A failed read is
    /// retried on the next tick; a delivery never is. Without core events
    /// (scripted control) there are none.
    pub(super) fn deliver_alerts(&mut self) {
        if self.observed.inbox().is_none() || self.alerts.seen.is_some() && !self.alerts.due {
            return;
        }
        self.alerts.due = false;
        let fired = match self.call("alerts", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Fired>>(
                value["alerts"].clone(),
            )?)
        }) {
            Ok(fired) => fired,
            Err(_) => {
                self.alerts.due = true;
                return;
            }
        };
        let listed = fired.iter().map(|alert| alert.id).collect();
        let Some(seen) = self.alerts.seen.replace(listed) else {
            return;
        };
        for alert in fired.iter().rev().filter(|alert| !seen.contains(&alert.id)) {
            let destination = alert.conversation_key.as_deref().and_then(|key| {
                self.state
                    .topics
                    .iter()
                    .rev()
                    .find(|topic| {
                        topic.conversation_key == key && !topic.deleted && !topic.superseded
                    })
                    .and_then(|topic| topic.destination.clone())
            });
            let _ = self
                .transport
                .alert(destination.as_ref(), &alert.text, alert.sound);
        }
    }
}
