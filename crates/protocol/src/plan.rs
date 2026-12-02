//! An agent's Progress: the todo list its harness reports natively, or the
//! one it sets for itself with `vendetta agent plan`. Kept in memory only.

use crate::{SizeLimit, reference};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};

/// At most this many items across all phases.
pub const MAX_ITEMS: usize = 256;
/// At most this many bytes of JSON.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoSnapshot {
    pub phases: Vec<TodoPhase>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoPhase {
    pub name: String,
    pub items: Vec<TodoItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
    Blocked,
    Abandoned,
}

impl TodoStatus {
    /// A status by its wire name, as `in_progress`.
    pub fn parse(name: &str) -> Option<Self> {
        use serde::de::value::{Error, StrDeserializer};
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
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
        let items: Vec<&TodoItem> = self.items().collect();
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

/// How a list compares with the one shown before it, as the chat posts it:
/// the full card once a plan is created or replaced, a short update for a
/// change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// No list before, or an empty one; now one with items.
    Created,
    /// Fewer than half of the larger list's items match: a new plan.
    Replaced,
    /// Matched items changed status, or items came or went.
    Changed(Vec<ItemChange>),
    /// Nothing the chat shows changed: same items and statuses, maybe
    /// reordered, regrouped, or relinked.
    Same,
    /// A list before; none now.
    Cleared,
}

/// One item's change between two lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemChange {
    pub kind: ChangeKind,
    /// The item as it is now; as it was, for `Removed`.
    pub item: TodoItem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    /// Back to pending.
    Pending,
    Started,
    Done,
    Blocked,
    Abandoned,
}

/// How items are matched: trimmed, inner whitespace collapsed, lowercased.
fn match_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl TodoSnapshot {
    /// Every item, in list order across phases.
    pub fn items(&self) -> impl Iterator<Item = &TodoItem> {
        self.phases.iter().flat_map(|phase| &phase.items)
    }

    /// For each of this list's items, in list order, the index in `old`'s
    /// list order of the item it continues: the first not yet matched whose
    /// text is the same but for case and spacing. Items have no ids (harness
    /// lists carry none), so an item whose text changed is a new one.
    pub fn matches(&self, old: &TodoSnapshot) -> Vec<Option<usize>> {
        let mut free: Vec<Option<String>> = old
            .items()
            .map(|item| Some(match_key(&item.text)))
            .collect();
        self.items()
            .map(|item| {
                let key = match_key(&item.text);
                let index = free.iter().position(|slot| slot.as_deref() == Some(&key))?;
                free[index] = None;
                Some(index)
            })
            .collect()
    }
}

/// What changed from `old` to `new`, either absent or empty for no list.
pub fn compare(old: Option<&TodoSnapshot>, new: Option<&TodoSnapshot>) -> Comparison {
    let old = old.filter(|list| !list.is_empty());
    let new = new.filter(|list| !list.is_empty());
    let (old, new) = match (old, new) {
        (None, None) => return Comparison::Same,
        (None, Some(_)) => return Comparison::Created,
        (Some(_), None) => return Comparison::Cleared,
        (Some(old), Some(new)) => (old, new),
    };
    let matches = new.matches(old);
    let before: Vec<&TodoItem> = old.items().collect();
    let matched = matches.iter().flatten().count();
    if matched * 2 < before.len().max(matches.len()) {
        return Comparison::Replaced;
    }
    let mut changes = Vec::new();
    for (item, index) in new.items().zip(&matches) {
        let kind = match index {
            None => ChangeKind::Added,
            Some(index) if before[*index].status == item.status => continue,
            Some(_) => match item.status {
                TodoStatus::Pending => ChangeKind::Pending,
                TodoStatus::InProgress => ChangeKind::Started,
                TodoStatus::Done => ChangeKind::Done,
                TodoStatus::Blocked => ChangeKind::Blocked,
                TodoStatus::Abandoned => ChangeKind::Abandoned,
            },
        };
        changes.push(ItemChange {
            kind,
            item: item.clone(),
        });
    }
    for (index, item) in before.iter().enumerate() {
        if !matches.contains(&Some(index)) {
            changes.push(ItemChange {
                kind: ChangeKind::Removed,
                item: (*item).clone(),
            });
        }
    }
    if changes.is_empty() {
        Comparison::Same
    } else {
        Comparison::Changed(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn statuses_parse_by_wire_name() {
        assert_eq!(
            TodoStatus::parse("in_progress"),
            Some(TodoStatus::InProgress)
        );
        assert_eq!(TodoStatus::parse("abandoned"), Some(TodoStatus::Abandoned));
        assert_eq!(TodoStatus::parse("InProgress"), None);
        assert_eq!(TodoStatus::parse(""), None);
    }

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

    fn list(items: &[(&str, TodoStatus)]) -> TodoSnapshot {
        TodoSnapshot {
            phases: vec![TodoPhase {
                name: "Plan".into(),
                items: items
                    .iter()
                    .map(|(text, status)| TodoItem::new(*text, *status))
                    .collect(),
            }],
        }
    }

    #[test]
    fn lists_compare_as_created_changed_replaced_same_or_cleared() {
        use TodoStatus::*;
        let old = list(&[
            ("Survey", Done),
            ("Build", InProgress),
            ("Test", Pending),
            ("Ship", Pending),
        ]);
        let empty = TodoSnapshot { phases: vec![] };
        assert_eq!(compare(None, Some(&old)), Comparison::Created);
        assert_eq!(compare(Some(&empty), Some(&old)), Comparison::Created);
        assert_eq!(compare(Some(&old), None), Comparison::Cleared);
        assert_eq!(compare(Some(&old), Some(&empty)), Comparison::Cleared);
        assert_eq!(compare(None, None), Comparison::Same);

        // Reordered, respaced, recased, regrouped: the same.
        let mut same = list(&[("test", Pending), ("  Survey ", Done), ("Ship", Pending)]);
        same.phases.push(TodoPhase {
            name: "Later".into(),
            items: vec![TodoItem::new("Build", InProgress)],
        });
        assert_eq!(compare(Some(&old), Some(&same)), Comparison::Same);

        let new = list(&[
            ("Survey", Done),
            ("Build", Done),
            ("Test", InProgress),
            ("Docs", Pending),
        ]);
        let Comparison::Changed(changes) = compare(Some(&old), Some(&new)) else {
            panic!("not changed");
        };
        let rows: Vec<_> = changes
            .iter()
            .map(|change| (change.kind, change.item.text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (ChangeKind::Done, "Build"),
                (ChangeKind::Started, "Test"),
                (ChangeKind::Added, "Docs"),
                (ChangeKind::Removed, "Ship"),
            ]
        );

        // Fewer than half match: a new plan.
        let other = list(&[("Survey", Done), ("Plan B", Pending), ("Do B", Pending)]);
        assert_eq!(compare(Some(&old), Some(&other)), Comparison::Replaced);
        // Half match: a change.
        let half = list(&[
            ("Survey", Done),
            ("Build", Done),
            ("New 1", Pending),
            ("New 2", Pending),
        ]);
        assert!(matches!(
            compare(Some(&old), Some(&half)),
            Comparison::Changed(_)
        ));

        // Duplicates pair in order.
        let twice = list(&[("Run", Done), ("Run", Pending)]);
        let again = list(&[("Run", Done), ("Run", Done)]);
        assert_eq!(again.matches(&twice), [Some(0), Some(1)]);
        let Comparison::Changed(changes) = compare(Some(&twice), Some(&again)) else {
            panic!("not changed");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ChangeKind::Done);
    }

    /// `fixtures/app/progress-plan.json`'s `plan`, which the server builds
    /// and the apps replay, holds what the worker takes and derives.
    #[test]
    fn the_progress_fixture_is_what_the_worker_derives() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/app/progress-plan.json")).unwrap();
        let fixture = &fixture["plan"];
        for (list, wire) in [
            (&fixture["snapshot"], &fixture["progress"]),
            (
                &fixture["all_done"]["snapshot"],
                &fixture["all_done"]["progress"],
            ),
        ] {
            let snapshot: TodoSnapshot = serde_json::from_value(list.clone()).unwrap();
            snapshot.validate().unwrap();
            let summary = snapshot.summary();
            let wire = &wire["summary"];
            assert_eq!(
                [
                    summary.done,
                    summary.total,
                    summary.in_progress,
                    summary.pending
                ],
                ["done", "total", "active", "pending"]
                    .map(|key| wire[key].as_u64().unwrap() as u32)
            );
            let text =
                |item: Option<TodoItem>| item.map(|item| json!(item.text)).unwrap_or_default();
            assert_eq!(text(summary.now), wire["now"]["text"]);
            assert_eq!(text(summary.next), wire["next"]["text"]);
            assert_eq!(text(summary.last_done), wire["last_done"]["text"]);
        }
    }
}
