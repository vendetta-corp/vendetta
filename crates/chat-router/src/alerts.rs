//! Agents' alerts and timers. The worker sets, fires, and cancels them; each
//! router follows every change after it starts and hands it to its transport
//! once, in the chat of the conversation that set the alert, or the root chat,
//! where it names its source.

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

/// What the worker credits an alert or a Live Activity to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Origin {
    pub kind: OriginKind,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub conversation_key: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Agent,
    Plugin,
    Process,
    #[serde(other)]
    Unknown,
}

impl Origin {
    /// The name as one line, empty as none.
    pub fn name(&self) -> Option<String> {
        let name = self
            .name
            .as_deref()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (!name.is_empty()).then_some(name)
    }

    /// What a root-chat alert or timer carries: a plugin or process, named.
    pub fn shown(&self) -> Option<crate::app_wire::Origin> {
        let kind = match self.kind {
            OriginKind::Plugin => crate::app_wire::OriginKind::Plugin,
            OriginKind::Process => crate::app_wire::OriginKind::Process,
            OriginKind::Agent | OriginKind::Unknown => return None,
        };
        Some(crate::app_wire::Origin {
            kind,
            name: Some(self.name()?),
            topic: None,
            via: None,
        })
    }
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
    #[serde(default)]
    origin: Option<Origin>,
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
            // An agent's alert is its chat's; only the root chat names its source.
            let origin = destination
                .is_none()
                .then(|| alert.origin.as_ref().and_then(Origin::shown))
                .flatten();
            let origin = origin.as_ref();
            let _ = match alert.state {
                State::Pending if alert.at_ms - alert.set_ms >= TIMER_MS => {
                    self.transport.timer_started(
                        destination,
                        alert.id,
                        &alert.text,
                        alert.at_ms,
                        alert.sound,
                        origin,
                    )
                }
                State::Pending => Ok(()),
                State::Fired => {
                    self.transport
                        .alert(destination, alert.id, &alert.text, alert.sound, origin)
                }
                State::Cancelled => self.transport.timer_cancelled(destination, alert.id),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(value: serde_json::Value) -> Origin {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn only_a_named_plugin_or_process_is_shown_in_the_root_chat() {
        let process = origin(json!({"kind": "process", "name": " bambu-watch-p1p "}));
        assert_eq!(
            process.shown(),
            Some(crate::app_wire::Origin {
                kind: crate::app_wire::OriginKind::Process,
                name: Some("bambu-watch-p1p".into()),
                topic: None,
                via: None,
            })
        );
        let plugin = origin(json!({"kind": "plugin", "name": "github"}));
        assert_eq!(
            plugin.shown().map(|shown| shown.kind),
            Some(crate::app_wire::OriginKind::Plugin)
        );
        for hidden in [
            json!({"kind": "agent", "name": "Coach", "conversation_key": "c"}),
            json!({"kind": "process", "name": "  "}),
            json!({"kind": "process"}),
            json!({"kind": "martian", "name": "x"}),
        ] {
            assert_eq!(origin(hidden.clone()).shown(), None, "{hidden}");
        }
    }
}
