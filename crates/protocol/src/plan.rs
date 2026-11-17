//! An agent's Progress: the todo list its harness reports natively, or the
//! one it sets for itself with `vendetta agent plan`. Kept in memory only.

use crate::{SizeLimit, reference};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};

/// At most this many items across all phases.
pub const MAX_ITEMS: usize = 256;
/// At most this many bytes of JSON.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TodoSnapshot {
    pub phases: Vec<TodoPhase>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TodoPhase {
    pub name: String,
    pub items: Vec<TodoItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
    /// Who does it: a reference link to an agent's chat,
    /// `vendetta://conversation/HASH`, or to one reply in it,
    /// `…/reply/ANCHOR`. Harness lists carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The change that holds its work: `vendetta://page/diff/change-ID`.
    /// Harness lists carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
}

impl TodoItem {
    pub fn new(text: impl Into<String>, status: TodoStatus) -> Self {
        Self {
            text: text.into(),
            status,
            link: None,
            change: None,
        }
    }
}

const CHANGE_LINK: &str = "vendetta://page/diff/change-";

/// Whether `link` is a reference link to a chat or one reply in it, as
/// `reference::link` writes it.
pub fn is_conversation_link(link: &str) -> bool {
    reference::parse(link)
        .is_some_and(|parsed| reference::link(&parsed.hash, parsed.anchor.as_deref()) == link)
}

/// Whether `link` is a change's link, `vendetta://page/diff/change-ID`.
pub fn is_change_link(link: &str) -> bool {
    link.strip_prefix(CHANGE_LINK).is_some_and(|id| {
        id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// What a list's summary line shows, derived by the server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TodoSummary {
    pub pending: u32,
    pub in_progress: u32,
    pub done: u32,
    pub blocked: u32,
    pub abandoned: u32,
    /// Every item but abandoned ones: "done of total".
    pub total: u32,
    /// The first item in progress, in list order.
    pub now: Option<TodoItem>,
    /// The first pending item after `now`, else the first pending one.
    pub next: Option<TodoItem>,
    /// The last done item in list order.
    pub last_done: Option<TodoItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
    Blocked,
    Abandoned,
}

impl TodoStatus {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "pending" => Self::Pending,
            "in_progress" => Self::InProgress,
            "done" => Self::Done,
            "blocked" => Self::Blocked,
            "abandoned" => Self::Abandoned,
            _ => return None,
        })
    }
}

impl TodoSnapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.phases.len() <= MAX_ITEMS
                && self
                    .phases
                    .iter()
                    .map(|phase| phase.items.len())
                    .sum::<usize>()
                    <= MAX_ITEMS,
            "Progress item count exceeds limit"
        );
        for item in self.phases.iter().flat_map(|phase| &phase.items) {
            if let Some(link) = &item.link {
                ensure!(
                    is_conversation_link(link),
                    "Not a chat or reply link: {link:?}"
                );
            }
            if let Some(change) = &item.change {
                ensure!(is_change_link(change), "Not a change link: {change:?}");
            }
        }
        serde_json::to_writer(SizeLimit::new(MAX_BYTES), self)
            .map_err(|_| anyhow!("Progress payload exceeds limit"))?;
        Ok(())
    }

    /// The counts and the items a summary line names.
    pub fn summary(&self) -> TodoSummary {
        let mut summary = TodoSummary::default();
        let mut now_at = None;
        let items: Vec<&TodoItem> = self.phases.iter().flat_map(|phase| &phase.items).collect();
        for (index, item) in items.iter().enumerate() {
            match item.status {
                TodoStatus::Pending => summary.pending += 1,
                TodoStatus::InProgress => {
                    summary.in_progress += 1;
                    now_at.get_or_insert(index);
                }
                TodoStatus::Done => {
                    summary.done += 1;
                    summary.last_done = Some((*item).clone());
                }
                TodoStatus::Blocked => summary.blocked += 1,
                TodoStatus::Abandoned => summary.abandoned += 1,
            }
        }
        summary.total = items.len() as u32 - summary.abandoned;
        summary.now = now_at.map(|index| items[index].clone());
        let pending = |item: &&&TodoItem| item.status == TodoStatus::Pending;
        summary.next = items
            .iter()
            .skip(now_at.unwrap_or(0))
            .find(pending)
            .or_else(|| items.iter().find(pending))
            .map(|item| (*item).clone());
        summary
    }

    /// Whether no phase has an item.
    pub fn is_empty(&self) -> bool {
        self.phases.iter().all(|phase| phase.items.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn todos_enforce_complete_count_and_payload_boundaries() {
        let mut snapshot = TodoSnapshot {
            phases: vec![TodoPhase {
                name: String::new(),
                items: vec![TodoItem::new("", TodoStatus::Pending); 256],
            }],
        };
        assert!(snapshot.validate().is_ok());
        snapshot.phases[0]
            .items
            .push(TodoItem::new("overflow", TodoStatus::Blocked));
        assert!(snapshot.validate().is_err());
        snapshot.phases[0].items.truncate(1);
        let overhead = serde_json::to_vec(&snapshot).unwrap().len();
        snapshot.phases[0].items[0].text = "x".repeat(64 * 1024 - overhead);
        assert!(snapshot.validate().is_ok());
        snapshot.phases[0].items[0].text.push('x');
        assert!(snapshot.validate().is_err());
        assert!(
            serde_json::from_value::<TodoSnapshot>(json!({
                "phases":[{"name":"phase","items":[{"text":"task","status":"completed"}]}]
            }))
            .is_err()
        );
    }

    #[test]
    fn items_take_validated_links_and_harness_lists_parse_without() {
        let harness: TodoSnapshot = serde_json::from_value(json!({
            "phases":[{"name":"Todos","items":[{"text":"task","status":"pending"}]}]
        }))
        .unwrap();
        assert_eq!(
            harness.phases[0].items[0],
            TodoItem::new("task", TodoStatus::Pending)
        );
        assert!(harness.validate().is_ok());
        assert!(!serde_json::to_string(&harness).unwrap().contains("link"));

        let chat = format!("vendetta://conversation/{}", "4f1c".repeat(8));
        let reply = format!("{chat}/reply/{}", "9a2e".repeat(4));
        let mut item = TodoItem::new("Fix login", TodoStatus::Done);
        item.link = Some(reply.clone());
        item.change = Some("vendetta://page/diff/change-ab12cd34".into());
        let snapshot = TodoSnapshot {
            phases: vec![TodoPhase {
                name: "Plan".into(),
                items: vec![item.clone()],
            }],
        };
        assert!(snapshot.validate().is_ok());
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["phases"][0]["items"][0]["link"], json!(reply));
        assert_eq!(
            serde_json::from_value::<TodoSnapshot>(value).unwrap(),
            snapshot
        );

        assert!(is_conversation_link(&chat));
        for bad in [
            "https://example.com",
            "vendetta://conversation/4F1C4F1C4F1C4F1C4F1C4F1C4F1C4F1C",
            "vendetta://conversation/4f1c",
            &format!("{chat}/reply/9a2e"),
            &format!("{chat}/"),
            "vendetta://page/diff/change-ab12cd34",
        ] {
            assert!(!is_conversation_link(bad), "{bad}");
            let mut wrong = snapshot.clone();
            wrong.phases[0].items[0].link = Some(bad.into());
            assert!(wrong.validate().is_err(), "{bad}");
        }
        for bad in [
            "change-ab12cd34",
            "vendetta://page/diff/change-ab12cd34-r2",
            "vendetta://page/diff/change-AB12CD34",
            &chat,
        ] {
            let mut wrong = snapshot.clone();
            wrong.phases[0].items[0].change = Some(bad.into());
            assert!(wrong.validate().is_err(), "{bad}");
        }
        assert!(
            serde_json::from_value::<TodoSnapshot>(json!({
                "phases":[{"name":"p","items":[{"text":"t","status":"done","links":[]}]}]
            }))
            .is_err()
        );
    }

    #[test]
    fn the_summary_names_now_next_and_the_last_done() {
        use TodoStatus::*;
        let phase = |name: &str, items: &[(&str, TodoStatus)]| TodoPhase {
            name: name.into(),
            items: items
                .iter()
                .map(|(text, status)| TodoItem::new(*text, *status))
                .collect(),
        };
        let snapshot = TodoSnapshot {
            phases: vec![
                phase("One", &[("a", Done), ("b", Pending), ("c", Done)]),
                phase(
                    "Two",
                    &[("d", InProgress), ("e", Abandoned), ("f", Pending)],
                ),
                phase("Three", &[("g", InProgress), ("h", Blocked)]),
            ],
        };
        let summary = snapshot.summary();
        assert_eq!(
            (summary.pending, summary.in_progress, summary.done),
            (2, 2, 2)
        );
        assert_eq!(
            (summary.blocked, summary.abandoned, summary.total),
            (1, 1, 7)
        );
        assert_eq!(summary.now.unwrap().text, "d");
        assert_eq!(summary.next.unwrap().text, "f");
        assert_eq!(summary.last_done.unwrap().text, "c");

        // Nothing pending after the active item: the first pending one.
        let snapshot = TodoSnapshot {
            phases: vec![phase("One", &[("a", Pending), ("b", InProgress)])],
        };
        assert_eq!(snapshot.summary().next.unwrap().text, "a");
        let empty = TodoSnapshot { phases: vec![] }.summary();
        assert_eq!(empty, TodoSummary::default());
    }
}
