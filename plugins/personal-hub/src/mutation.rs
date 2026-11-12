//! An owner's task edit, from the chooser or an app, checked before it
//! reaches the hub.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

/// Checks an owner's task edit from a plugin and returns the hub `mutate`
/// request. Only plain task fields change. A snooze sets `snoozed_until` alone,
/// so it never moves a deadline or start, and a title arrives with explicit
/// dates so the hub never reads dates out of its words. Edits name the task's
/// current hash, so a stale view conflicts instead of overwriting.
pub fn task_mutation(request: &Value) -> Result<Value> {
    const FIELDS: [&str; 8] = [
        "title",
        "details",
        "status",
        "priority",
        "scheduled",
        "deadline",
        "snoozed_until",
        "project_ids",
    ];
    let object = request
        .as_object()
        .context("Task change must be an object")?;
    ensure!(
        object.keys().all(|key| matches!(
            key.as_str(),
            "id" | "expected_hash" | "mutation_id" | "patch"
        )),
        "Unsupported task change field"
    );
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let mutation_id = text("mutation_id").context("Task changes need a mutation ID")?;
    ensure!(mutation_id.len() <= 128, "Task mutation ID is too long");
    let patch = object
        .get("patch")
        .and_then(Value::as_object)
        .filter(|patch| !patch.is_empty())
        .context("Task change needs a patch")?;
    ensure!(
        patch.keys().all(|key| FIELDS.contains(&key.as_str())),
        "Task changes may only edit title, notes, status, priority, dates, snooze, and projects"
    );
    let id = text("id");
    match id {
        Some(_) => ensure!(
            text("expected_hash").is_some(),
            "Editing a task needs its current hash"
        ),
        None => {
            ensure!(
                object.get("expected_hash").is_none(),
                "A new task has no hash"
            );
            ensure!(patch.contains_key("title"), "A new task needs a title");
        }
    }
    if let Some(title) = patch.get("title") {
        let title = title.as_str().map(str::trim).unwrap_or_default();
        ensure!(
            !title.is_empty() && title.len() <= 1024,
            "Task titles are 1 to 1024 bytes"
        );
        ensure!(
            patch.contains_key("scheduled") && patch.contains_key("deadline"),
            "A title change states its dates explicitly"
        );
    }
    if let Some(details) = patch.get("details") {
        ensure!(
            details
                .as_str()
                .is_some_and(|details| details.len() <= 16 * 1024),
            "Task notes are up to 16 KiB of text"
        );
    }
    if patch.contains_key("snoozed_until") {
        ensure!(
            patch.len() == 1,
            "Snoozing changes nothing else, never the deadline"
        );
    }
    if let Some(status) = patch.get("status") {
        ensure!(
            matches!(
                status.as_str(),
                Some("open" | "in_progress" | "blocked" | "done" | "canceled")
            ),
            "Invalid task status"
        );
    }
    if let Some(priority) = patch.get("priority") {
        ensure!(
            matches!(
                priority.as_str(),
                Some("low" | "normal" | "high" | "urgent")
            ),
            "Invalid task priority"
        );
    }
    if let Some(projects) = patch.get("project_ids") {
        // Muxscope project names, which match hub project IDs where both exist.
        ensure!(
            projects.as_array().is_some_and(|projects| {
                projects.len() <= 8
                    && projects.iter().all(|project| {
                        project.as_str().is_some_and(|project| {
                            (1..=128).contains(&project.len())
                                && !project.chars().any(char::is_control)
                        })
                    })
            }),
            "Task projects are up to 8 names of 1 to 128 bytes"
        );
    }
    for key in ["scheduled", "deadline", "snoozed_until"] {
        if let Some(value) = patch.get(key) {
            ensure!(
                value.is_null() || value.is_string() || value.is_object(),
                "Invalid {key}"
            );
        }
    }
    let mut mutation = json!({"mutation_id": mutation_id, "patch": patch});
    if let Some(id) = id {
        mutation["id"] = json!(id);
        mutation["expected_hash"] = json!(text("expected_hash"));
    }
    Ok(mutation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_task_changes_are_narrow_and_never_move_deadlines_on_snooze() {
        let edit = |patch: Value| {
            task_mutation(
                &json!({"id":"task_a","expected_hash":"h","mutation_id":"m","patch":patch}),
            )
        };
        let accepted = edit(json!({"status":"done"})).unwrap();
        assert_eq!(
            accepted,
            json!({"id":"task_a","expected_hash":"h","mutation_id":"m","patch":{"status":"done"}})
        );
        edit(json!({"snoozed_until":"2026-10-25T09:00:00Z"})).unwrap();
        edit(json!({"title":"Call","scheduled":null,"deadline":{"date":"2026-10-30"}})).unwrap();
        edit(json!({"priority":"urgent"})).unwrap();
        edit(json!({"project_ids":["xdealer"]})).unwrap();
        edit(json!({"project_ids":[]})).unwrap();
        edit(json!({"details":"- one\n- two"})).unwrap();
        edit(json!({"details":""})).unwrap();
        for patch in [
            json!({"details":null}),
            json!({"details":"x".repeat(16 * 1024 + 1)}),
            json!({"project_ids":"xdealer"}),
            json!({"project_ids":[""]}),
            json!({"project_ids":["a\nb"]}),
            json!({"project_ids":[1]}),
            json!({"snoozed_until":"2026-10-25T09:00:00Z","deadline":null}),
            json!({"title":"Finish tomorrow"}),
            json!({"status":"deleted"}),
            json!({"priority":"critical"}),
            json!({"reminder_times":[]}),
            json!({"raw_text":"x"}),
            json!({"revision":3}),
            json!({}),
        ] {
            assert!(edit(patch.clone()).is_err(), "{patch}");
        }
        assert!(
            task_mutation(&json!({"id":"task_a","mutation_id":"m","patch":{"status":"done"}}))
                .is_err(),
            "an edit without its hash could overwrite a newer task"
        );
        assert!(task_mutation(&json!({"mutation_id":"m","patch":{"status":"open"}})).is_err());
        assert!(
            task_mutation(&json!({"patch":{"title":"x","scheduled":null,"deadline":null}}))
                .is_err()
        );
        assert_eq!(
            task_mutation(
                &json!({"mutation_id":"n","patch":{"title":"x","scheduled":null,"deadline":null}})
            )
            .unwrap(),
            json!({"mutation_id":"n","patch":{"title":"x","scheduled":null,"deadline":null}})
        );
    }
}
