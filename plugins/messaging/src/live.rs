//! Agents' and plugins' Live Activities. The worker keeps them; each router
//! rereads them after a `live` event (or a resync) and hands the whole list to
//! its transport with each activity's chat. Only the app shows them.

use super::Router;
use crate::Destination;
use serde::Deserialize;
use serde_json::json;

#[derive(Default)]
pub(super) struct Live {
    /// A reread is due; true at the start so the first tick reads the list.
    pub(super) due: bool,
    pub(super) read: bool,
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
