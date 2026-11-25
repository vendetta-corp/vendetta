//! Vendetta's own state files, rewritten for Chats.
use super::{CHATS, Edit, OLD_PROJECTS, PathMap, Paths};
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{fs, path::Path};

/// Keys whose value names a project or its tmux session.
const PROJECT_KEYS: [&str; 3] = ["project", "tmux_session", "requested_tmux_session"];

/// Relabel old project names and move every stored absolute path under a
/// moved folder or renamed transcript folder, anywhere in `value`. Returns
/// the strings changed.
fn relabel(value: &mut Value, map: &PathMap, claude: &Path) -> usize {
    match value {
        Value::Object(object) => object
            .iter_mut()
            .map(|(key, value)| match value {
                Value::String(text)
                    if PROJECT_KEYS.contains(&key.as_str())
                        && OLD_PROJECTS.contains(&text.as_str()) =>
                {
                    *text = CHATS.to_owned();
                    1
                }
                _ => relabel(value, map, claude),
            })
            .sum(),
        Value::Array(items) => items
            .iter_mut()
            .map(|item| relabel(item, map, claude))
            .sum(),
        Value::String(text) => match map.rewrite(claude, text) {
            Some(new) => {
                *text = new;
                1
            }
            None => 0,
        },
        _ => 0,
    }
}

/// Every top-level entry of an array (or every value of an object) changed.
fn relabel_entries(value: &mut Value, map: &PathMap, claude: &Path) -> usize {
    match value {
        Value::Array(items) => items
            .iter_mut()
            .filter_map(|item| (relabel(item, map, claude) > 0).then_some(()))
            .count(),
        other => usize::from(relabel(other, map, claude) > 0),
    }
}

/// Edit one JSON file with `change`, which returns how many entries it changed.
/// When the original parses as `T`, the result must too.
fn edit<T: DeserializeOwned>(
    path: &Path,
    change: impl FnOnce(&mut Value) -> usize,
) -> Result<Option<Edit>> {
    let Ok(raw) = fs::read(path) else {
        return Ok(None);
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(None);
    };
    let changes = change(&mut value);
    if changes == 0 {
        return Ok(None);
    }
    let pretty = raw.windows(3).any(|window| window == b"\n  ");
    let mut contents = if pretty {
        serde_json::to_vec_pretty(&value)?
    } else {
        serde_json::to_vec(&value)?
    };
    if raw.ends_with(b"\n") {
        contents.push(b'\n');
    }
    if serde_json::from_slice::<T>(&raw).is_ok() {
        serde_json::from_slice::<T>(&contents)
            .with_context(|| format!("The rewritten {} would not load", path.display()))?;
    }
    Ok(Some(Edit {
        path: path.to_path_buf(),
        to: path.to_path_buf(),
        contents,
        changes,
    }))
}

fn json_files(dir: &Path, prefix: &str) -> Vec<std::path::PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .collect();
    files.sort();
    files
}

/// What the scheduler checks of `schedules/state.json`.
#[derive(serde::Deserialize)]
struct Schedules {
    #[serde(rename = "records")]
    _records: Vec<vendetta_schedule::Record>,
}

/// Every state file's edit.
pub(super) fn edits(paths: &Paths, map: &PathMap) -> Result<Vec<Edit>> {
    let state = &paths.state;
    let claude = paths.claude.as_path();
    let mut edits = Vec::new();
    let generic = |value: &mut Value| relabel_entries(value, map, claude);

    for file in json_files(&state.join("history"), "") {
        edits.extend(edit::<Vec<vendetta_protocol::history::Entry>>(
            &file, generic,
        )?);
    }
    for file in json_files(&state.join("conversation-launches"), "") {
        edits.extend(edit::<Value>(&file, generic)?);
    }
    for file in json_files(&state.join("notifications/lifecycle"), "") {
        edits.extend(edit::<crate::agents::lifecycle::Request>(&file, |value| {
            usize::from(relabel(value, map, claude) > 0)
        })?);
    }
    edits.extend(edit::<Schedules>(
        &state.join("schedules/state.json"),
        |value| match value.get_mut("records") {
            Some(records) => {
                relabel_entries(records, map, claude)
                    + value
                        .get_mut("history")
                        .map_or(0, |history| relabel_entries(history, map, claude))
            }
            None => generic(value),
        },
    )?);
    edits.extend(edit::<Value>(
        &state.join("schedules/hub-binding.json"),
        generic,
    )?);
    edits.extend(edit::<Value>(
        &state.join("personal-hub/state.json"),
        |value| {
            value
                .get_mut("binding")
                .map_or(0, |binding| usize::from(relabel(binding, map, claude) > 0))
        },
    )?);
    edits.extend(edit::<Value>(&state.join("canvas.json"), |value| {
        canvas(value, map, claude)
    })?);
    edits.extend(edit::<Value>(
        &state.join("notifications/media/index.json"),
        generic,
    )?);
    edits.extend(messaging::edits(state, map, claude)?);
    Ok(edits)
}

/// `canvas.json`: the two old projects become one Chats entry with the
/// Master's colour (else the other's), and remembered folders move.
fn canvas(value: &mut Value, map: &PathMap, claude: &Path) -> usize {
    let Some(projects) = value.get_mut("projects").and_then(Value::as_object_mut) else {
        return 0;
    };
    let master = projects.remove(OLD_PROJECTS[1]);
    let conversations = projects.remove(OLD_PROJECTS[0]);
    let mut changes = usize::from(master.is_some()) + usize::from(conversations.is_some());
    if let Some(merged) = master.or(conversations)
        && !projects.contains_key(CHATS)
    {
        projects.insert(CHATS.to_owned(), merged);
    }
    for project in projects.values_mut() {
        if let Some(Value::String(folder)) = project.get_mut("folder")
            && let Some(new) = map.rewrite(claude, folder)
        {
            *folder = new;
            changes += 1;
        }
    }
    changes
}

mod messaging;
