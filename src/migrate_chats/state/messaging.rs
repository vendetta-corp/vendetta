//! Messaging state: the app's groups and the router's project records merge
//! into one Chats group, and every destination in a merged group moves to it.
use super::{CHATS, Edit, OLD_PROJECTS, PathMap, edit, json_files, relabel};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

/// Group ids folded into `target`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Merge {
    pub from: BTreeSet<String>,
    pub target: Option<String>,
}

fn chats_like(name: &str) -> bool {
    name == CHATS || OLD_PROJECTS.contains(&name)
}

/// The group a merge keeps: Chats's own, else the Master's, else the
/// conversations project's.
fn pick<'a>(named: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> Merge {
    let mut ids: Vec<(usize, String)> = Vec::new();
    for (name, id) in named {
        let rank = match name {
            CHATS => 0,
            "vendetta-master" => 1,
            "conversations" => 2,
            _ => continue,
        };
        if let Some(id) = id {
            ids.push((rank, id.to_owned()));
        }
    }
    ids.sort();
    let target = ids.first().map(|(_, id)| id.clone());
    let from = ids
        .into_iter()
        .map(|(_, id)| id)
        .filter(|id| Some(id) != target.as_ref())
        .collect();
    Merge { from, target }
}

/// Every destination (an object with a `channel`) in a merged group moves to
/// the kept one.
fn regroup(value: &mut Value, merge: &Merge) -> usize {
    let Some(target) = &merge.target else {
        return 0;
    };
    match value {
        Value::Object(object) => {
            let mut changes = 0;
            if object.contains_key("channel")
                && let Some(Value::String(group)) = object.get_mut("group")
                && merge.from.contains(group)
            {
                *group = target.clone();
                changes += 1;
            }
            changes
                + object
                    .values_mut()
                    .map(|value| regroup(value, merge))
                    .sum::<usize>()
        }
        Value::Array(items) => items.iter_mut().map(|item| regroup(item, merge)).sum(),
        _ => 0,
    }
}

/// `app-topics.json`: `groups {id: project}`, each topic's `group`, and its
/// launch's project.
fn app_topics(value: &mut Value, map: &PathMap, claude: &Path, merge: &mut Merge) -> usize {
    let mut changes = 0;
    if let Some(groups) = value.get_mut("groups").and_then(Value::as_object_mut) {
        *merge = pick(
            groups
                .iter()
                .filter_map(|(id, name)| Some((name.as_str()?, Some(id.as_str())))),
        );
        for id in &merge.from {
            groups.remove(id);
            changes += 1;
        }
        if let Some(target) = &merge.target
            && groups.get(target).and_then(Value::as_str) != Some(CHATS)
        {
            groups.insert(target.clone(), json!(CHATS));
            changes += 1;
        }
    }
    if let Some(topics) = value.get_mut("topics").and_then(Value::as_object_mut) {
        for topic in topics.values_mut() {
            let mut changed = 0;
            if let (Some(target), Some(Value::String(group))) =
                (&merge.target, topic.get_mut("group"))
                && merge.from.contains(group)
            {
                *group = target.clone();
                changed += 1;
            }
            changed += relabel(topic, map, claude);
            changes += usize::from(changed > 0);
        }
    }
    changes
}

/// A router's state, `messaging-PLATFORM-ACCOUNT-OWNER.json`: its project
/// records merge into one Chats record (the app's kept group on the app),
/// destinations follow, then names and paths as everywhere.
fn router(value: &mut Value, map: &PathMap, claude: &Path, app: &Merge) -> usize {
    let is_app = value.get("platform").and_then(Value::as_str) == Some("app");
    let mut changes = 0;
    let mut merge = Merge::default();
    if let Some(projects) = value.get_mut("projects").and_then(Value::as_array_mut) {
        let named = || {
            projects.iter().filter_map(|group| {
                let name = group.get("project")?.as_str()?;
                chats_like(name).then(|| (name, group.get("id").and_then(Value::as_str)))
            })
        };
        let records: Vec<(String, Option<String>)> = named()
            .map(|(name, id)| (name.to_owned(), id.map(ToOwned::to_owned)))
            .collect();
        merge = pick(named());
        // On the app, the router's group ids are the app's: keep the app's.
        if is_app && app.target.is_some() {
            merge.from.extend(merge.target.take());
            merge.from.extend(app.from.iter().cloned());
            merge.target = app.target.clone();
            merge.from.retain(|id| Some(id) != merge.target.as_ref());
        }
        let kept = json!({"project": CHATS, "id": merge.target});
        let already = records.len() == 1 && records[0] == (CHATS.to_owned(), merge.target.clone());
        if !records.is_empty() && !already {
            let at = projects
                .iter()
                .position(|group| {
                    group
                        .get("project")
                        .and_then(Value::as_str)
                        .is_some_and(chats_like)
                })
                .unwrap_or(projects.len());
            projects.retain(|group| {
                !group
                    .get("project")
                    .and_then(Value::as_str)
                    .is_some_and(chats_like)
            });
            projects.insert(at.min(projects.len()), kept);
            changes += records.len();
        }
    }
    changes + regroup(value, &merge) + relabel(value, map, claude)
}

pub(super) fn edits(state: &Path, map: &PathMap, claude: &Path) -> Result<Vec<Edit>> {
    let dir = state.join("notifications");
    let mut edits = Vec::new();
    let mut app = Merge::default();
    edits.extend(edit::<Value>(&dir.join("app-topics.json"), |value| {
        app_topics(value, map, claude, &mut app)
    })?);
    // The closure runs on any readable file, so `app` holds the kept group
    // even once it is merged.
    for file in json_files(&dir, "messaging-") {
        edits.extend(edit::<Value>(&file, |value| {
            router(value, map, claude, &app)
        })?);
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_master_group_is_kept_over_the_conversations_group() {
        let merge = pick(
            [
                ("conversations", Some("g2")),
                ("web", Some("g3")),
                ("vendetta-master", Some("g1")),
            ]
            .into_iter(),
        );
        assert_eq!(merge.target.as_deref(), Some("g1"));
        assert_eq!(merge.from, BTreeSet::from(["g2".to_owned()]));
        let merge = pick([("conversations", Some("g2"))].into_iter());
        assert_eq!(merge.target.as_deref(), Some("g2"));
        assert!(merge.from.is_empty());
    }
}
