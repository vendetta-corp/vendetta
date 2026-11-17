//! Agents' alerts and timers. The worker sets, fires, and cancels them; each
//! router follows every change after it starts and hands it to its transport
//! once, in the chat of the conversation that set the alert, or the root chat.

use super::Router;
use crate::app_wire::AlertSound;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

/// An alert set this far ahead is a timer, which its chat counts down.
const TIMER_MS: i64 = 10_000;

#[derive(Default)]
pub(super) struct Alerts {
    /// Each alert the worker listed at the last read, in its state then;
    /// `None` until the baseline read, which hands nothing on.
    seen: Option<HashMap<u64, State>>,
    /// The worker reported a change since the last read.
    pub(super) due: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Pending,
    Fired,
    Cancelled,
}

#[derive(Deserialize)]
pub struct Listed {
    pub id: u64,
    text: String,
    #[serde(default)]
    sound: AlertSound,
    #[serde(default)]
    conversation_key: Option<String>,
    set_ms: i64,
    at_ms: i64,
    pub state: State,
}

impl Router {
    /// Reads the alerts after the worker reports a change and hands each new
    /// change to the transport, oldest first: a timer set ten seconds or more
    /// ahead starts, a due alert sounds, a cancelled one stops. The first read
    /// is a baseline, so nothing from before this router started is replayed
    /// and alerts already waiting then start no timer. A failed read is
    /// retried on the next tick; a delivery never is. Without core events
    /// (scripted control) there are none.
    pub(super) fn deliver_alerts(&mut self) {
        if self.observed.inbox().is_none() || self.alerts.seen.is_some() && !self.alerts.due {
            return;
        }
        self.alerts.due = false;
        let listed = match self.call("alerts", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["alerts"].clone(),
            )?)
        }) {
            Ok(listed) => listed,
            Err(_) => {
                self.alerts.due = true;
                return;
            }
        };
        let current = listed.iter().map(|alert| (alert.id, alert.state)).collect();
        let Some(seen) = self.alerts.seen.replace(current) else {
            return;
        };
        for alert in listed.iter().rev() {
            let before = seen.get(&alert.id).copied();
            if before == Some(alert.state) {
                continue;
            }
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
            let destination = destination.as_ref();
            let _ = match alert.state {
                State::Pending if alert.at_ms - alert.set_ms >= TIMER_MS => self
                    .transport
                    .timer_started(destination, alert.id, &alert.text, alert.at_ms, alert.sound),
                State::Pending => Ok(()),
                State::Fired => {
                    self.transport
                        .alert(destination, alert.id, &alert.text, alert.sound)
                }
                State::Cancelled => self.transport.timer_cancelled(destination, alert.id),
            };
        }
    }
}
