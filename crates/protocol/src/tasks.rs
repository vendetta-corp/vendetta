//! The `tasks` service (docs/protocol.md, "Tasks"): one plugin serves the
//! owner's tasks to the chooser, the apps, messaging, and the HUD. Its
//! `projection` answers a [`Projection`]; `task_mutate` takes a guarded edit.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The service's name; whichever plugin serves it is the task source.
pub const SERVICE: &str = "tasks";
/// The change event the serving plugin raises when its tasks change.
pub const EVENT: &str = "tasks";
pub const PROJECTION: &str = "projection";
pub const TASK_MUTATE: &str = "task_mutate";

/// Every task, whole, as one snapshot. Clients show nothing from one that is
/// not `complete` rather than a shorter list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Projection {
    /// Changes whenever anything below changes.
    pub generation: String,
    pub complete: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    /// The IANA zone whole-day dates are in.
    pub timezone: String,
    /// When the snapshot was taken, RFC 3339.
    pub as_of: String,
    pub tasks: Vec<Task>,
    /// Captures that are not tasks yet; clients count them.
    #[serde(default)]
    pub pending: Vec<Pending>,
    /// Display names of the ids in `project_ids`.
    #[serde(default)]
    pub project_names: BTreeMap<String, String>,
    /// Display problems, such as a project name that could not be read;
    /// clients note that some exist, never show them.
    #[serde(default)]
    pub presentation_warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    /// The task's current version; an edit names it.
    pub hash: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// `open`, `in_progress`, `blocked`, `done`, or `canceled`.
    pub status: String,
    /// `low`, `normal`, `high`, or `urgent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// Muxscope project names; none makes the task personal.
    #[serde(default)]
    pub project_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<When>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<When>,
    /// RFC 3339 instants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_reminder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminder_times: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// A start or deadline: an exact moment (`instant`, with `local` the same
/// moment in `zone`'s offset) or a whole day (`date`, with `sort_instant`
/// its start for a start, its end for a deadline).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct When {
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_instant: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
}

impl Projection {
    /// A source's snapshot as the contract carries it: the fields above,
    /// nothing else of the source's.
    pub fn normalize(snapshot: Value) -> anyhow::Result<Value> {
        let projection: Self = serde_json::from_value(snapshot)?;
        Ok(serde_json::to_value(projection)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizing_keeps_the_contract_and_drops_the_rest() {
        let normalized = Projection::normalize(json!({
            "generation": "g", "complete": true, "errors": [], "timezone": "Europe/Athens",
            "as_of": "2026-11-13T10:00:00Z", "enabled": true,
            "pending": [{"id": "c1", "text": "private capture", "source_path": "Inbox.md"}],
            "tasks": [{"id": "t", "hash": "h", "title": "Call", "status": "open",
                "source_path": "Tasks/t.md", "revision": 3,
                "deadline": {"date": "2026-11-14", "zone": "Europe/Athens",
                    "sort_instant": "2026-11-14T21:59:59Z"}}],
        }))
        .unwrap();
        assert_eq!(normalized["pending"], json!([{"id": "c1"}]));
        assert!(normalized.get("enabled").is_none());
        assert!(normalized["tasks"][0].get("source_path").is_none());
        assert_eq!(normalized["tasks"][0]["deadline"]["date"], "2026-11-14");
        assert_eq!(normalized["project_names"], json!({}));
        assert!(Projection::normalize(json!({"complete": true})).is_err());
    }
}
