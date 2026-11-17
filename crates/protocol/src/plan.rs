//! An agent's plan: the todo list its harness reports natively, or the one it
//! sets for itself with `vendetta agent plan`. Kept in memory only.

use crate::SizeLimit;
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
            "Todo count exceeds limit"
        );
        serde_json::to_writer(SizeLimit::new(MAX_BYTES), self)
            .map_err(|_| anyhow!("Todo payload exceeds limit"))?;
        Ok(())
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
                items: vec![
                    TodoItem {
                        text: String::new(),
                        status: TodoStatus::Pending
                    };
                    256
                ],
            }],
        };
        assert!(snapshot.validate().is_ok());
        snapshot.phases[0].items.push(TodoItem {
            text: "overflow".into(),
            status: TodoStatus::Blocked,
        });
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
}
