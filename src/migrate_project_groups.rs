//! `vendetta migrate-project-groups`: the one-shot re-keying of messaging's
//! project groups saved by name to their project records' ids (#40), so a
//! project's chats from before records stay in its one group. Delete this
//! module after deploy.
//!
//! A group's name matches the record of that name, else the one record with a
//! checkout or worktree of that folder name. On the app, groups of one record
//! merge into one, its chats with them; a Discord category is re-keyed only
//! when its record has none yet, since its channels cannot move offline.
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use vendetta_protocol::{
    CHATS,
    rpc::projects::{CHATS_ID, ProjectRecord},
};

/// What separates a received shared project from its sharer in a group's key.
const SHARED: char = '\u{e000}';

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Print what it would do and change nothing.
    #[arg(long)]
    dry_run: bool,
}

pub(crate) fn command(args: Args) -> Result<()> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let answers = vendetta_protocol::socket_path()
        .is_ok_and(|path| std::os::unix::net::UnixStream::connect(path).is_ok());
    run(
        &vendetta_protocol::state_directory(),
        args.dry_run,
        &stamp,
        answers,
        &mut std::io::stdout(),
    )
    .map(|_| ())
}

/// The record a group's key names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    id: String,
    name: String,
    /// The record's own name, not one of its checkouts' folders.
    exact: bool,
}

struct Records {
    ids: BTreeSet<String>,
    by_name: HashMap<String, Target>,
    by_folder: HashMap<String, Option<Target>>,
}

impl Records {
    fn new(records: &[ProjectRecord]) -> Self {
        let mut ids = BTreeSet::new();
        let mut by_name = HashMap::new();
        let mut by_folder: HashMap<String, Option<Target>> = HashMap::new();
        for record in records.iter().filter(|r| !r.chats && r.id != CHATS_ID) {
            ids.insert(record.id.clone());
            by_name.insert(
                record.name.clone(),
                Target {
                    id: record.id.clone(),
                    name: record.name.clone(),
                    exact: true,
                },
            );
            for checkout in &record.checkouts {
                let folder = checkout.path.trim_end_matches('/');
                let Some(folder) = folder.rsplit('/').next().filter(|f| !f.is_empty()) else {
                    continue;
                };
                let target = Target {
                    id: record.id.clone(),
                    name: record.name.clone(),
                    exact: false,
                };
                by_folder
                    .entry(folder.to_owned())
                    .and_modify(|found| {
                        // A folder name two records share names neither.
                        if found.as_ref().is_some_and(|found| found.id != target.id) {
                            *found = None;
                        }
                    })
                    .or_insert(Some(target));
            }
        }
        Self {
            ids,
            by_name,
            by_folder,
        }
    }

    /// The record a name-keyed group's `key` is; none for Chats, a shared
    /// project, a key that is an id already, or a name no record answers to.
    fn find(&self, key: &str) -> Option<Target> {
        if key == CHATS || key.contains(SHARED) || self.ids.contains(key) {
            return None;
        }
        self.by_name
            .get(key)
            .or_else(|| self.by_folder.get(key)?.as_ref())
            .cloned()
    }
}

/// The app's groups folded into one per record: each dropped group's id to
/// the kept one, and each kept group's record.
#[derive(Debug, Default, PartialEq, Eq)]
struct Merge {
    into: BTreeMap<String, String>,
    kept: BTreeMap<String, Target>,
}

/// App group ids (`g` and a number) in the order they were made.
fn made_order(id: &str) -> (usize, &str) {
    (id.len(), id)
}

/// `app-topics.json`: `groups {id: key}`, `group_names`, each topic's
/// `group` and its launch's project.
fn app_topics(value: &mut Value, records: &Records, merge: &mut Merge) -> usize {
    let Some(groups) = value.get("groups").and_then(Value::as_object) else {
        return 0;
    };
    // Each record's groups: by its id already, or by a name of it.
    let mut of: BTreeMap<String, Vec<(String, Option<Target>)>> = BTreeMap::new();
    for (group, key) in groups {
        let Some(key) = key.as_str() else { continue };
        if records.ids.contains(key) {
            of.entry(key.to_owned())
                .or_default()
                .push((group.clone(), None));
        } else if let Some(target) = records.find(key) {
            of.entry(target.id.clone())
                .or_default()
                .push((group.clone(), Some(target)));
        }
    }
    let names = value
        .get("group_names")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (id, mut found) in of {
        if found.iter().all(|(_, target)| target.is_none()) {
            continue;
        }
        // The group already keyed by the id, else the one named for the
        // record, else the oldest.
        found.sort_by(|(a, ta), (b, tb)| {
            let rank = |target: &Option<Target>| match target {
                None => 0,
                Some(target) if target.exact => 1,
                Some(_) => 2,
            };
            (rank(ta), made_order(a)).cmp(&(rank(tb), made_order(b)))
        });
        let name = found
            .iter()
            .find_map(|(_, target)| target.as_ref().map(|t| t.name.clone()))
            .or_else(|| {
                names
                    .get(&found[0].0)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let kept = found[0].0.clone();
        merge.kept.insert(
            kept.clone(),
            Target {
                id: id.clone(),
                name,
                exact: true,
            },
        );
        for (group, _) in &found[1..] {
            merge.into.insert(group.clone(), kept.clone());
        }
    }
    if merge.kept.is_empty() {
        return 0;
    }
    let object = value.as_object_mut().expect("an object, as read");
    let mut changes = 0;
    {
        let groups = object
            .get_mut("groups")
            .and_then(Value::as_object_mut)
            .expect("read above");
        for group in merge.into.keys() {
            groups.remove(group);
            changes += 1;
        }
        for (group, target) in &merge.kept {
            if groups.get(group).and_then(Value::as_str) != Some(target.id.as_str()) {
                groups.insert(group.clone(), json!(target.id));
                changes += 1;
            }
        }
    }
    let names = object
        .entry("group_names")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(names) = names.as_object_mut() {
        for group in merge.into.keys() {
            names.remove(group);
        }
        for (group, target) in &merge.kept {
            if !target.name.is_empty() {
                names.insert(group.clone(), json!(target.name));
            }
        }
    }
    if let Some(topics) = object.get_mut("topics").and_then(Value::as_object_mut) {
        for topic in topics.values_mut() {
            let mut changed = false;
            if let Some(Value::String(group)) = topic.get_mut("group")
                && let Some(kept) = merge.into.get(group)
            {
                *group = kept.clone();
                changed = true;
            }
            if let Some(Value::String(project)) = topic.pointer_mut("/launch/project")
                && let Some(target) = records.find(project)
            {
                *project = target.id;
                changed = true;
            }
            changes += usize::from(changed);
        }
    }
    changes
}

/// Every destination (an object with a `channel`) in a dropped group moves
/// to the kept one.
fn regroup(value: &mut Value, into: &BTreeMap<String, String>) -> usize {
    match value {
        Value::Object(object) => {
            let mut changes = 0;
            if object.contains_key("channel")
                && let Some(Value::String(group)) = object.get_mut("group")
                && let Some(kept) = into.get(group)
            {
                *group = kept.clone();
                changes += 1;
            }
            changes
                + object
                    .values_mut()
                    .map(|value| regroup(value, into))
                    .sum::<usize>()
        }
        Value::Array(items) => items.iter_mut().map(|item| regroup(item, into)).sum(),
        _ => 0,
    }
}

fn group_record(project: &str, name: &str, id: Option<&str>) -> Value {
    json!({"project": project, "name": name, "id": id, "named": false})
}

/// A router's state, `messaging-PLATFORM-ACCOUNT-OWNER.json`: its project
/// groups re-keyed. On the app its group ids are the app's, so they follow
/// the app's merge; elsewhere a group is re-keyed when its record has none.
fn router(
    value: &mut Value,
    records: &Records,
    app: &Merge,
    file: &str,
    notes: &mut Vec<String>,
) -> usize {
    let is_app = value.get("platform").and_then(Value::as_str) == Some("app");
    let Some(projects) = value.get_mut("projects").and_then(Value::as_array_mut) else {
        return 0;
    };
    let key = |group: &Value| {
        group
            .get("project")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let id_of = |group: &Value| group.get("id").and_then(Value::as_str).map(str::to_owned);
    let mut changes = 0;
    let mut into = BTreeMap::new();
    if is_app {
        let mut kept_at: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<Value> = Vec::new();
        for group in projects.drain(..) {
            let id = id_of(&group);
            let kept = id
                .as_deref()
                .map(|id| app.into.get(id).map_or(id, String::as_str));
            let Some(target) = kept.and_then(|kept| app.kept.get(kept).map(|t| (kept, t))) else {
                out.push(group);
                continue;
            };
            let (kept, target) = (target.0.to_owned(), target.1);
            if id.as_deref() != Some(kept.as_str()) {
                into.insert(id.clone().unwrap_or_default(), kept.clone());
            }
            let record = group_record(&target.id, &target.name, Some(&kept));
            match kept_at.get(&kept) {
                Some(&at) => {
                    out[at] = record;
                    changes += 1;
                }
                None => {
                    if key(&group) != target.id {
                        changes += 1;
                    }
                    kept_at.insert(kept, out.len());
                    out.push(if key(&group) == target.id {
                        group
                    } else {
                        record
                    });
                }
            }
        }
        *projects = out;
    } else {
        let mut claimed: BTreeSet<String> = projects.iter().map(key).collect();
        // The record's own name first, then its checkouts' folders.
        let mut order: Vec<(usize, Target)> = projects
            .iter()
            .enumerate()
            .filter_map(|(at, group)| Some((at, records.find(&key(group))?)))
            .collect();
        order.sort_by_key(|(at, target)| (!target.exact, *at));
        for (at, target) in order {
            let old = key(&projects[at]);
            if claimed.insert(target.id.clone()) {
                let id = id_of(&projects[at]);
                projects[at] = group_record(&target.id, &target.name, id.as_deref());
                claimed.remove(&old);
                changes += 1;
            } else {
                notes.push(format!(
                    "{file}: {old}'s category is left as it is: {} has one already, and \
                     channels cannot move between categories here",
                    target.name
                ));
            }
        }
    }
    changes + regroup(value, &into)
}

/// A file rewritten in place.
struct Edit {
    path: PathBuf,
    contents: Vec<u8>,
    changes: usize,
}

fn edit(path: &Path, change: impl FnOnce(&mut Value) -> usize) -> Result<Option<Edit>> {
    let Ok(raw) = fs::read(path) else {
        return Ok(None);
    };
    let mut value: Value =
        serde_json::from_slice(&raw).with_context(|| format!("Read {}", path.display()))?;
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
    Ok(Some(Edit {
        path: path.to_path_buf(),
        contents,
        changes,
    }))
}

fn json_files(dir: &Path, prefix: &str) -> Vec<PathBuf> {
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

#[derive(Default, serde::Deserialize)]
struct Saved {
    #[serde(default)]
    projects: Vec<ProjectRecord>,
}

fn run(
    state: &Path,
    dry_run: bool,
    stamp: &str,
    worker_answers: bool,
    out: &mut dyn Write,
) -> Result<usize> {
    ensure!(
        dry_run || !worker_answers,
        "The worker is running: stop it first (its control socket answers), or look with --dry-run"
    );
    let saved: Saved = vendetta_protocol::load_state(
        state,
        "projects.json",
        16 * 1024 * 1024,
        "The saved projects are too large",
        "Invalid saved projects",
    )?;
    ensure!(
        !saved.projects.is_empty(),
        "No project records yet: run the new worker once, so it records its projects, then stop it and run this again"
    );
    let records = Records::new(&saved.projects);
    let dir = state.join("notifications");
    let mut edits = Vec::new();
    let mut notes = Vec::new();
    let mut app = Merge::default();
    edits.extend(edit(&dir.join("app-topics.json"), |value| {
        app_topics(value, &records, &mut app)
    })?);
    for file in json_files(&dir, "messaging-") {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        edits.extend(edit(&file, |value| {
            router(value, &records, &app, &name, &mut notes)
        })?);
    }
    // App groups no record answers to stay keyed by name.
    let mut left: Vec<String> = fs::read(dir.join("app-topics.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|value| value.get("groups").and_then(Value::as_object).cloned())
        .into_iter()
        .flatten()
        .filter_map(|(_, key)| key.as_str().map(str::to_owned))
        .filter(|key| {
            key != CHATS
                && !key.contains(SHARED)
                && !records.ids.contains(key)
                && records.find(key).is_none()
        })
        .collect();
    left.sort();
    if !left.is_empty() {
        notes.push(format!(
            "{} app groups no record answers to stay keyed by name: {}",
            left.len(),
            left.join(", ")
        ));
    }
    writeln!(out, "Project groups migration")?;
    for note in &notes {
        writeln!(out, "Note: {note}")?;
    }
    let changes: usize = edits.iter().map(|edit| edit.changes).sum();
    if changes == 0 {
        writeln!(out, "Nothing to change: already migrated.")?;
        return Ok(0);
    }
    let verb = if dry_run { "Would" } else { "Will" };
    for (kept, target) in &app.kept {
        let merged: Vec<&str> = app
            .into
            .iter()
            .filter(|(_, into)| *into == kept)
            .map(|(from, _)| from.as_str())
            .collect();
        writeln!(
            out,
            "{verb} key app group {kept} by {} ({}){}",
            target.id,
            target.name,
            if merged.is_empty() {
                String::new()
            } else {
                format!(", its chats joined by {}'s", merged.join(", "))
            }
        )?;
    }
    for edit in &edits {
        writeln!(
            out,
            "{verb} rewrite {} ({} changes)",
            edit.path.display(),
            edit.changes
        )?;
    }
    if dry_run {
        writeln!(out, "Dry run: nothing written.")?;
        return Ok(changes);
    }
    let backup = state
        .join("recovery")
        .join(format!("project-groups-migration-{stamp}"));
    ensure!(!backup.exists(), "{} already exists", backup.display());
    fs::create_dir_all(&backup)?;
    for edit in &edits {
        let name = edit.path.file_name().context("A file has a name")?;
        fs::copy(&edit.path, backup.join(name))
            .with_context(|| format!("Back up {}", edit.path.display()))?;
    }
    writeln!(out, "Backup: {}", backup.display())?;
    for edit in &edits {
        write_atomic(&edit.path, &edit.contents)?;
    }
    writeln!(out, "Done: {changes} changes.")?;
    Ok(changes)
}

/// Replace `path` with `contents` through a temporary file and a rename,
/// keeping its permissions.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let metadata = fs::metadata(path).with_context(|| format!("Read {}", path.display()))?;
    let name = path.file_name().context("A file has a name")?;
    let temp = path.with_file_name(format!(".{}.migrate-groups", name.to_string_lossy()));
    // A temporary an interrupted run left would block this one forever.
    let _ = fs::remove_file(&temp);
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .with_context(|| format!("Create {}", temp.display()))?;
        file.write_all(contents)?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()?;
    }
    fs::rename(&temp, path).with_context(|| format!("Replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests;
