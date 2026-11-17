//! Plans agents set for themselves (`vendetta agent plan`), served as their
//! todos beside the harness's own. Kept in memory only, as harness todos are:
//! a plan is the agent's status text, never persisted.

use crate::agents::interactive::TodoSnapshot;
use std::collections::HashMap;
use std::sync::Mutex;

struct Entry {
    /// The process that set it; another process of the conversation drops it.
    process_key: String,
    /// `None` after `clear`: the harness's older list stays hidden too.
    plan: Option<TodoSnapshot>,
    /// The harness's list when last read, `None` before a read succeeded. A
    /// harness reporting a different non-empty list wrote since: it wins.
    harness: Option<Option<TodoSnapshot>>,
}

static PLANS: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

fn plans<T>(change: impl FnOnce(&mut HashMap<String, Entry>) -> T) -> T {
    let mut plans = PLANS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    change(plans.get_or_insert_with(HashMap::new))
}

/// Sets `conversation`'s plan, set by its process `process_key`, with the
/// harness's list as it stands (`None` when unreadable). An empty plan
/// clears it. Drops plans of exited processes and of the same process's
/// earlier conversations.
pub(crate) fn set(
    conversation: &str,
    process_key: &str,
    plan: Option<TodoSnapshot>,
    harness: Option<Option<TodoSnapshot>>,
    alive: impl Fn(&str) -> bool,
) {
    plans(|plans| {
        plans.retain(|key, entry| {
            key != conversation && entry.process_key != process_key && alive(&entry.process_key)
        });
        plans.insert(
            conversation.to_owned(),
            Entry {
                process_key: process_key.to_owned(),
                plan: plan.filter(|plan| !plan.is_empty()),
                harness,
            },
        );
    });
}

/// What `conversation`'s process `process_key` shows: its own plan unless
/// the harness reported a newer list, else the harness's
/// `(supported, todos)`. A harness that could not be read leaves its plan.
pub(crate) fn shown(
    conversation: &str,
    process_key: &str,
    harness: anyhow::Result<(bool, Option<TodoSnapshot>)>,
) -> anyhow::Result<(bool, Option<TodoSnapshot>)> {
    plans(|plans| {
        let Some(entry) = plans.get_mut(conversation) else {
            return harness;
        };
        if entry.process_key != process_key {
            plans.remove(conversation);
            return harness;
        }
        let Ok((supported, todos)) = harness else {
            return Ok((true, entry.plan.clone()));
        };
        if !supported {
            return Ok((true, entry.plan.clone()));
        }
        let newer = todos.as_ref().is_some_and(|todos| !todos.is_empty())
            && entry.harness.as_ref().is_some_and(|seen| *seen != todos);
        if newer {
            plans.remove(conversation);
            return Ok((supported, todos));
        }
        entry.harness = Some(todos);
        Ok((true, entry.plan.clone()))
    })
}

#[cfg(test)]
pub(crate) fn reset() {
    plans(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::plan::{TodoItem, TodoPhase, TodoStatus};

    fn plan(text: &str) -> TodoSnapshot {
        TodoSnapshot {
            phases: vec![TodoPhase {
                name: "Plan".into(),
                items: vec![TodoItem {
                    text: text.into(),
                    status: TodoStatus::InProgress,
                }],
            }],
        }
    }

    fn harness(todos: Option<TodoSnapshot>) -> anyhow::Result<(bool, Option<TodoSnapshot>)> {
        Ok((true, todos))
    }

    // One test: the store is process-wide.
    #[test]
    fn the_newest_writer_wins_and_the_plan_follows_its_process() {
        reset();
        let alive = |_: &str| true;
        // No plan: the harness's answer, unsupported included.
        assert_eq!(shown("c", "p", Ok((false, None))).unwrap(), (false, None));

        // Set over a harness with no todos tool: shown, supported.
        set("c", "p", Some(plan("Build")), Some(None), alive);
        assert_eq!(
            shown("c", "p", Ok((false, None))).unwrap(),
            (true, Some(plan("Build")))
        );
        // An unreadable harness leaves it.
        assert_eq!(
            shown("c", "p", Err(anyhow::anyhow!("gone"))).unwrap(),
            (true, Some(plan("Build")))
        );

        // Set over the harness's own list: shown until the harness changes it.
        set("c", "p", Some(plan("Mine")), Some(Some(plan("Old"))), alive);
        assert_eq!(
            shown("c", "p", harness(Some(plan("Old")))).unwrap().1,
            Some(plan("Mine"))
        );
        // A harness reset is no write.
        assert_eq!(
            shown("c", "p", harness(None)).unwrap().1,
            Some(plan("Mine"))
        );
        // A newer harness list wins and the plan is gone.
        assert_eq!(
            shown("c", "p", harness(Some(plan("Old")))).unwrap().1,
            Some(plan("Old"))
        );
        assert_eq!(shown("c", "p", harness(None)).unwrap().1, None);

        // Clearing hides the harness's older list too; an empty plan clears.
        set("c", "p", None, Some(Some(plan("Old"))), alive);
        assert_eq!(
            shown("c", "p", harness(Some(plan("Old")))).unwrap(),
            (true, None)
        );
        let empty = TodoSnapshot { phases: vec![] };
        set("c", "p", Some(empty), Some(None), alive);
        assert_eq!(shown("c", "p", harness(None)).unwrap(), (true, None));

        // Another process of the conversation drops it.
        set("c", "p", Some(plan("Build")), Some(None), alive);
        assert_eq!(shown("c", "q", Ok((false, None))).unwrap(), (false, None));
        assert_eq!(shown("c", "p", Ok((false, None))).unwrap(), (false, None));

        // A new conversation of the process drops the old one's; an exited
        // process's goes at the next set.
        set("c", "p", Some(plan("One")), Some(None), alive);
        set("d", "p", Some(plan("Two")), Some(None), alive);
        assert_eq!(shown("c", "p", Ok((false, None))).unwrap(), (false, None));
        set("e", "r", Some(plan("Three")), Some(None), |key| key != "p");
        assert_eq!(shown("d", "p", Ok((false, None))).unwrap(), (false, None));
        assert_eq!(
            shown("e", "r", Ok((false, None))).unwrap().1,
            Some(plan("Three"))
        );
        reset();
    }
}
