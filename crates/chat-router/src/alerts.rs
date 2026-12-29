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
    /// Each alert the worker listed at the last read, in its state then and
    /// with the other worker that set it; `None` until the baseline read, which
    /// hands nothing on.
    seen: Option<HashMap<u64, (State, Option<String>)>>,
    /// When the baseline was read.
    since_ms: i64,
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

pub use vendetta_protocol::rpc::alerts::{Origin, OriginKind};

/// Clean one-line text, bounded to `max` characters, empty as none.
fn clean_line(text: &str, max: usize) -> Option<String> {
    let stripped: String = text
        .chars()
        .filter(|c| !vendetta_kit::secret_card::hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(max).collect();
    (!cut.is_empty()).then_some(cut)
}

/// An origin's name as one line, empty as none.
pub fn origin_name(origin: &Origin) -> Option<String> {
    clean_line(&origin.name, 128)
}

/// What a root-chat alert or timer carries in `origin`: a plugin or process, named.
pub fn shown_origin(origin: &Origin) -> Option<crate::app_wire::Origin> {
    let kind = match origin.kind {
        OriginKind::Plugin => crate::app_wire::OriginKind::Plugin,
        OriginKind::Process => crate::app_wire::OriginKind::Process,
        OriginKind::Agent => return None,
    };
    Some(crate::app_wire::Origin {
        kind,
        name: Some(origin_name(origin)?),
        topic: None,
        via: None,
    })
}

/// Extra root-chat notice metadata (`Message::notice`): the computer (preferring
/// the coordinator-listed `worker_name` for fleet alerts, except `"Coordinator"`
/// set over the coordinator's link) and what a tap opens.
pub fn shown_notice(origin: &Origin, worker_name: Option<&str>) -> Option<crate::app_wire::Notice> {
    if origin.kind == OriginKind::Agent {
        return None;
    }
    let origin_computer = origin.computer.as_deref().and_then(|s| clean_line(s, 64));
    let worker_computer = worker_name.and_then(|s| clean_line(s, 64));
    let computer = match (origin_computer.as_deref(), worker_computer) {
        (Some("Coordinator"), _) => origin_computer,
        (_, Some(listed)) => Some(listed),
        _ => origin_computer,
    };
    let target = origin.target.as_ref().and_then(|target| {
        let kind = clean_line(&target.kind, 32)?;
        Some(crate::app_wire::NoticeTarget {
            kind,
            name: target.name.as_deref().and_then(|s| clean_line(s, 128)),
        })
    });
    (computer.is_some() || target.is_some()).then_some(crate::app_wire::Notice { computer, target })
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
    worker: Option<String>,
    #[serde(default)]
    posted: bool,
    #[serde(default, deserialize_with = "vendetta_protocol::rpc::lenient")]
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
        let mut current: HashMap<_, _> = listed
            .iter()
            .map(|alert| (alert.id, (alert.state, alert.worker.clone())))
            .collect();
        let seen = self.alerts.seen.take();
        // Another worker's that is not listed: kept while that worker is away, so
        // one that ended is not told again, and dropped once it left the fleet,
        // where a waiting one is over, as a run that ended does. A worker that
        // lists others lists no more of its ended ones than its newest.
        let unlisted: Vec<_> = (seen.iter().flatten())
            .filter(|(id, _)| !current.contains_key(id))
            .filter_map(|(id, (state, worker))| Some((*id, *state, worker.clone()?)))
            .filter(|(_, state, worker)| {
                let lists = |alert: &Listed| alert.worker.as_ref() == Some(worker);
                *state == State::Pending || !listed.iter().any(lists)
            })
            .collect();
        let mut over = Vec::new();
        let mut worker_names: HashMap<String, String> = HashMap::new();
        let needs_workers = !unlisted.is_empty()
            || listed
                .iter()
                .any(|alert| alert.worker.is_some() && alert.conversation_key.is_none());
        let fleet_reply = needs_workers
            .then(|| self.call("list_workers", json!({})).ok())
            .flatten();
        let fleet = fleet_reply
            .as_ref()
            .and_then(|told| told["workers"].as_array());
        if let Some(fleet) = fleet {
            for known in fleet {
                if let (Some(id), Some(name)) = (known["id"].as_str(), known["name"].as_str()) {
                    worker_names.insert(id.to_owned(), name.to_owned());
                }
            }
        }
        for (id, state, worker) in unlisted {
            if fleet.is_some_and(|fleet| fleet.iter().all(|known| known["id"] != *worker)) {
                over.extend((state == State::Pending).then_some(id));
            } else {
                current.insert(id, (state, Some(worker)));
            }
        }
        self.alerts.seen = Some(current);
        let Some(seen) = seen else {
            self.alerts.since_ms = chrono::Utc::now().timestamp_millis();
            return;
        };
        for id in over {
            if !self.commit_or_skip() {
                return;
            }
            let _ = self.transport.unrecorded().timer_cancelled(None, id);
        }
        for alert in listed.iter().rev() {
            let before = seen.get(&alert.id).map(|(state, _)| *state);
            if before == Some(alert.state) {
                continue;
            }
            // Another worker's first listed now, as its link came up after the
            // baseline: what is from before that is no news either.
            let at = match alert.state {
                State::Pending => alert.set_ms,
                State::Fired | State::Cancelled => alert.at_ms,
            };
            if before.is_none() && alert.worker.is_some() && at <= self.alerts.since_ms {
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
            let worker_name = alert
                .worker
                .as_deref()
                .and_then(|id| worker_names.get(id).map(String::as_str));
            let origin = destination
                .is_none()
                .then(|| alert.origin.as_ref().and_then(shown_origin))
                .flatten();
            let notice = destination
                .is_none()
                .then(|| {
                    alert
                        .origin
                        .as_ref()
                        .and_then(|origin| shown_notice(origin, worker_name))
                })
                .flatten();
            let origin = origin.as_ref();
            let notice = notice.as_ref();
            if !self.commit_or_skip() {
                return;
            }
            // Where alerts don't sound, the worker's own word is a message.
            if alert.posted
                && alert.state == State::Fired
                && !self.transport.capabilities().secret_cards
                && let Some(root) = self.transport.root_chat()
            {
                let _ = self.notice(&root, &alert.text);
                continue;
            }
            let _ = match alert.state {
                State::Pending if alert.at_ms - alert.set_ms >= TIMER_MS => {
                    self.transport.unrecorded().timer_started(
                        destination,
                        alert.id,
                        &alert.text,
                        alert.at_ms,
                        alert.sound,
                        origin,
                        notice,
                    )
                }
                State::Pending => Ok(()),
                State::Fired => self.transport.unrecorded().alert(
                    destination,
                    alert.id,
                    &alert.text,
                    alert.sound,
                    origin,
                    notice,
                ),
                State::Cancelled => self
                    .transport
                    .unrecorded()
                    .timer_cancelled(destination, alert.id),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(value: serde_json::Value) -> Option<crate::app_wire::Origin> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(default, deserialize_with = "vendetta_protocol::rpc::lenient")]
            origin: Option<Origin>,
        }
        let entry: Entry = serde_json::from_value(json!({ "origin": value })).unwrap();
        entry.origin.as_ref().and_then(shown_origin)
    }

    fn notice(
        value: serde_json::Value,
        worker_name: Option<&str>,
    ) -> Option<crate::app_wire::Notice> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(default, deserialize_with = "vendetta_protocol::rpc::lenient")]
            origin: Option<Origin>,
        }
        let entry: Entry = serde_json::from_value(json!({ "origin": value })).unwrap();
        entry
            .origin
            .as_ref()
            .and_then(|o| shown_notice(o, worker_name))
    }

    /// An origin this build cannot read is left out, never the whole listing.
    #[test]
    fn only_a_named_plugin_or_process_is_shown_in_the_root_chat() {
        assert_eq!(
            origin(json!({"kind": "process", "name": " bambu-watch-p1p "})),
            Some(crate::app_wire::Origin {
                kind: crate::app_wire::OriginKind::Process,
                name: Some("bambu-watch-p1p".into()),
                topic: None,
                via: None,
            })
        );
        // Coordinator-listed worker name wins over raw OS hostname, except for "Coordinator".
        assert_eq!(
            notice(
                json!({
                    "kind": "process",
                    "name": "vendetta",
                    "computer": "raw-hostname",
                    "target": {"kind": "resources"}
                }),
                Some("mac"),
            ),
            Some(crate::app_wire::Notice {
                computer: Some("mac".into()),
                target: Some(crate::app_wire::NoticeTarget {
                    kind: "resources".into(),
                    name: None,
                }),
            })
        );
        assert_eq!(
            notice(
                json!({
                    "kind": "process",
                    "name": "vendetta",
                    "computer": "Coordinator",
                    "target": {"kind": "resources"}
                }),
                Some("mac"),
            )
            .and_then(|n| n.computer),
            Some("Coordinator".into()),
        );
        assert_eq!(
            origin(json!({"kind": "plugin", "name": "github"})).map(|shown| shown.kind),
            Some(crate::app_wire::OriginKind::Plugin)
        );
        for hidden in [
            json!({"kind": "agent", "name": "Coach", "conversation_key": "c"}),
            json!({"kind": "process", "name": "  "}),
            json!({"kind": "process"}),
            json!({"kind": "martian", "name": "x"}),
        ] {
            assert_eq!(origin(hidden.clone()), None, "{hidden}");
        }
    }
}
