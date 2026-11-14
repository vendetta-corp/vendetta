//! Agents' and plugins' Live Activities. The worker keeps them; each router
//! rereads them after a `live` event (or a resync) and hands the whole list to
//! its transport with each activity's chat. The status activity counts the
//! Overview's lanes: the router rereads the worker's `overview` after agents
//! change, at most every [`OVERVIEW_GAP`], and hands the lanes on with each
//! agent's chat. Only the app shows them.

use super::Router;
use crate::Destination;
use serde::Deserialize;
use serde_json::json;

/// The soonest the overview is read again after agents change.
const OVERVIEW_GAP: std::time::Duration = std::time::Duration::from_secs(2);
/// The overview is read at least this often, changes or not.
const OVERVIEW_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Live {
    /// A reread is due; true at the start so the first tick reads the list.
    pub(super) due: bool,
    pub(super) read: bool,
    /// Agents changed since the overview was last read.
    pub(super) overview_due: bool,
    overview_read: Option<std::time::Instant>,
}

/// One agent of the Overview's lanes as the status activity shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusAgent {
    /// As the Overview titles it: clean, else the provider's name.
    pub title: String,
    pub destination: Option<Destination>,
    /// It waits on an approval, not a question.
    pub approval: bool,
}

/// The Overview's live lanes, as the dashboard draws them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StatusSource {
    /// The longest wait first.
    pub needs: Vec<StatusAgent>,
    /// The most recently active first.
    pub working: Vec<StatusAgent>,
    pub ready: u32,
}

/// One activity as the worker lists it, and its chat.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct Listed {
    pub id: String,
    #[serde(default)]
    pub conversation_key: Option<String>,
    pub content: muxscope_kit::live::Content,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub state: String,
    #[serde(default)]
    pub dismiss_ms: Option<i64>,
}

impl Router {
    pub(super) fn deliver_live(&mut self) {
        if self.observed.inbox().is_none() || self.live.read && !self.live.due {
            return;
        }
        self.live.due = false;
        let listed = match self.call("live", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["activities"].clone(),
            )?)
        }) {
            Ok(listed) => listed,
            Err(_) => {
                self.live.due = true;
                return;
            }
        };
        self.live.read = true;
        let shown: Vec<(Listed, Option<Destination>)> = listed
            .into_iter()
            .map(|activity| {
                let destination = activity.conversation_key.as_deref().and_then(|key| {
                    self.state
                        .topics
                        .iter()
                        .rev()
                        .find(|topic| {
                            topic.conversation_key == key && !topic.deleted && !topic.superseded
                        })
                        .and_then(|topic| topic.destination.clone())
                });
                (activity, destination)
            })
            .collect();
        self.transport.live_activities(&shown);
    }
}

impl Router {
    /// Rereads the overview after agents changed, at most every
    /// [`OVERVIEW_GAP`] and at least every [`OVERVIEW_EVERY`], and hands its
    /// lanes to the transport.
    pub(super) fn deliver_overview(&mut self) {
        if self.observed.inbox().is_none() {
            return;
        }
        let elapsed = self.live.overview_read.map(|at| at.elapsed());
        let due = match elapsed {
            None => true,
            Some(elapsed) => {
                (self.live.overview_due && elapsed >= OVERVIEW_GAP) || elapsed >= OVERVIEW_EVERY
            }
        };
        if !due {
            return;
        }
        // A failed read is tried again after the gap, not every tick.
        self.live.overview_read = Some(std::time::Instant::now());
        let Ok(overview) = self.call("overview", json!({})) else {
            self.live.overview_due = true;
            return;
        };
        self.live.overview_due = false;
        let lanes = muxscope_protocol::overview::lanes(&overview);
        let agent = |agent: &&serde_json::Value| {
            let key = agent["conversation_key"].as_str().unwrap_or_default();
            let destination = self
                .state
                .topics
                .iter()
                .rev()
                .find(|topic| {
                    !key.is_empty()
                        && topic.conversation_key == key
                        && !topic.deleted
                        && !topic.superseded
                })
                .and_then(|topic| topic.destination.clone());
            StatusAgent {
                title: overview_title(agent),
                destination,
                approval: agent["state"] == "approval",
            }
        };
        let source = StatusSource {
            needs: lanes.needs.iter().map(agent).collect(),
            working: lanes.working.iter().map(agent).collect(),
            ready: lanes.ready.len() as u32,
        };
        self.transport.live_status(&source);
    }
}

/// The title the Overview shows: clean, else the provider's name.
fn overview_title(agent: &serde_json::Value) -> String {
    let clean = muxscope_app_wire::clean_title(agent["title"].as_str().unwrap_or_default(), None);
    if !clean.is_empty() {
        return clean;
    }
    let provider = agent["provider"].as_str().unwrap_or_default();
    let mut chars = provider.chars();
    chars.next().map_or_else(
        || "Agent".into(),
        |first| first.to_uppercase().chain(chars).collect(),
    )
}
