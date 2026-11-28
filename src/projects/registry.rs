//! Projects as records (docs/dev/projects.md): every repository an agent of
//! this worker ran in is one, with each checkout or worktree it was seen in,
//! and Chats holds every cwd in no repository. Kept in `projects.json`; the
//! worker keeps them until a coordinator does.

use super::identity;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event,
    rpc::projects::{CHATS_ID, Checkout, CheckoutRef, CheckoutState, HOST, ProjectRecord},
};

const FILE: &str = "projects.json";
const LOCK: &str = "projects.lock";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most records kept; past it, those with no checkout left go first.
const MAX_RECORDS: usize = 500;
const MAX_CHECKOUTS: usize = 64;
const MAX_NAME: usize = 128;
/// A gone checkout is forgotten this long after it was last seen.
const GONE_FOR_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// A checkout seen again is saved when last saved longer ago than this.
const SEEN_SAVED_MS: i64 = 60 * 60 * 1000;
/// How long a folder's project is reused before its repository is read again.
const FRESH: Duration = Duration::from_secs(30);
const MAX_CACHED: usize = 4096;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    projects: Vec<ProjectRecord>,
}

/// Where a folder is: its project, and the checkout it is in (none in Chats).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    pub id: String,
    pub checkout: Option<CheckoutRef>,
}

impl Located {
    fn chats() -> Self {
        Self {
            id: CHATS_ID.into(),
            checkout: None,
        }
    }
}

struct Cache {
    folders: HashMap<String, (Located, Instant)>,
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

static PUBLISH: OnceLock<Publish> = OnceLock::new();
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// How the worker announces a changed record; set once it serves.
pub(crate) fn install(publish: Publish) {
    let _ = PUBLISH.set(publish);
}

fn publish() {
    if let Some(publish) = PUBLISH.get() {
        publish(&Event::Projects);
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The project and checkout of `cwd` on this worker, the record made or the
/// checkout added when new. Cached for a while per folder.
pub(crate) fn locate(cwd: &str) -> Located {
    {
        let cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((located, at)) = cache.as_ref().and_then(|cache| cache.folders.get(cwd))
            && at.elapsed() < FRESH
        {
            return located.clone();
        }
    }
    let located = match observe_in(&vendetta_protocol::state_directory(), cwd, now_ms()) {
        Ok((located, changed)) => {
            if changed {
                publish();
            }
            located
        }
        Err(error) => {
            eprintln!("Projects: {error:#}");
            Located::chats()
        }
    };
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(|| Cache {
        folders: HashMap::new(),
    });
    if cache.folders.len() >= MAX_CACHED {
        cache.folders.clear();
    }
    cache
        .folders
        .insert(cwd.to_owned(), (located.clone(), Instant::now()));
    located
}

fn forget_cached() {
    *CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Reads `cwd`'s repository and files it: whether the records changed.
fn observe_in(dir: &Path, cwd: &str, now: i64) -> Result<(Located, bool)> {
    if vendetta_protocol::in_chats(cwd) {
        return Ok((Located::chats(), false));
    }
    let path = Path::new(cwd);
    let Some(root) = identity::root(path) else {
        // A folder that is gone may still be in a known checkout.
        if !path.exists() {
            let saved = read(dir)?;
            if let Some(located) = known_checkout(&saved, path) {
                return Ok((located, false));
            }
        }
        return Ok((Located::chats(), false));
    };
    let id = identity::id(&root, HOST);
    let top = root.top.to_string_lossy().into_owned();
    let base = root
        .main_top()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project")
        .to_owned();
    let mut changed = false;
    update_in(dir, |saved| {
        let (write, new) = file(saved, &id, &base, &top, now);
        changed = new;
        write
    })?;
    Ok((
        Located {
            id,
            checkout: Some(CheckoutRef {
                place: HOST.into(),
                path: top,
            }),
        },
        changed,
    ))
}

fn known_checkout(saved: &Saved, path: &Path) -> Option<Located> {
    saved
        .projects
        .iter()
        .flat_map(|record| record.checkouts.iter().map(move |c| (record, c)))
        .filter(|(_, checkout)| checkout.place == HOST && path.starts_with(&checkout.path))
        .max_by_key(|(_, checkout)| checkout.path.len())
        .map(|(record, checkout)| Located {
            id: record.id.clone(),
            checkout: Some(CheckoutRef {
                place: HOST.into(),
                path: checkout.path.clone(),
            }),
        })
}

/// Files checkout `top` of project `id`: the record made, named from `base`,
/// or the checkout added or seen again. Whether to save, and whether anything
/// but a time changed.
fn file(saved: &mut Saved, id: &str, base: &str, top: &str, now: i64) -> (bool, bool) {
    let mut changed = false;
    let index = match saved.projects.iter().position(|record| record.id == id) {
        Some(index) => index,
        None => {
            changed = true;
            let name = free_name(saved, id, base);
            saved.projects.push(ProjectRecord {
                id: id.into(),
                name,
                default_place: HOST.into(),
                created_ms: now,
                ..ProjectRecord::default()
            });
            make_room(saved);
            match saved.projects.iter().position(|record| record.id == id) {
                Some(index) => index,
                None => return (true, true),
            }
        }
    };
    let record = &mut saved.projects[index];
    let mut stale = false;
    match record
        .checkouts
        .iter_mut()
        .find(|checkout| checkout.place == HOST && checkout.path == top)
    {
        Some(checkout) => {
            if checkout.state != CheckoutState::Present {
                checkout.state = CheckoutState::Present;
                changed = true;
            }
            // Saved again now and then, so a gone one's week counts from about when it went.
            stale = now - checkout.seen_ms > SEEN_SAVED_MS;
            checkout.seen_ms = now;
        }
        None => {
            record.checkouts.push(Checkout {
                place: HOST.into(),
                path: top.into(),
                seen_ms: now,
                state: CheckoutState::Present,
            });
            if record.checkouts.len() > MAX_CHECKOUTS {
                record
                    .checkouts
                    .sort_by_key(|c| std::cmp::Reverse(c.seen_ms));
                record.checkouts.truncate(MAX_CHECKOUTS);
            }
            changed = true;
        }
    }
    (changed || stale, changed)
}

/// A name no other record has: `base`, else the remote's `owner/repo`, else
/// numbered.
fn free_name(saved: &Saved, id: &str, base: &str) -> String {
    let taken = |name: &str| {
        name.eq_ignore_ascii_case(vendetta_protocol::CHATS)
            || saved
                .projects
                .iter()
                .any(|record| record.name.eq_ignore_ascii_case(name))
    };
    let base: String = base
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let base = if base.is_empty() {
        "project".into()
    } else {
        base
    };
    if !taken(&base) {
        return base;
    }
    if let Some(path) = id
        .strip_prefix("git:")
        .and_then(|url| url.split_once('/'))
        .map(|(_, p)| p)
    {
        let parts: Vec<&str> = path.rsplit('/').take(2).collect();
        let owned = parts.into_iter().rev().collect::<Vec<_>>().join("/");
        if !taken(&owned) {
            return owned;
        }
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

fn make_room(saved: &mut Saved) {
    while saved.projects.len() > MAX_RECORDS {
        let oldest = saved
            .projects
            .iter()
            .enumerate()
            .min_by_key(|(_, record)| {
                (
                    record
                        .checkouts
                        .iter()
                        .any(|c| c.state == CheckoutState::Present),
                    record
                        .checkouts
                        .iter()
                        .map(|c| c.seen_ms)
                        .max()
                        .unwrap_or(0),
                )
            })
            .map(|(index, _)| index);
        match oldest {
            Some(index) => {
                saved.projects.remove(index);
            }
            None => break,
        }
    }
}

/// Marks this worker's checkouts whose folder is gone, and forgets those gone
/// a week. Whether anything changed.
fn sweep(saved: &mut Saved, now: i64) -> bool {
    let mut changed = false;
    for record in &mut saved.projects {
        let before = record.checkouts.len();
        record.checkouts.retain(|checkout| {
            checkout.place != HOST
                || checkout.state == CheckoutState::Present
                || now - checkout.seen_ms < GONE_FOR_MS
        });
        changed |= record.checkouts.len() != before;
        for checkout in &mut record.checkouts {
            if checkout.place == HOST
                && checkout.state == CheckoutState::Present
                && !Path::new(&checkout.path).is_dir()
            {
                checkout.state = CheckoutState::Gone;
                changed = true;
            }
        }
    }
    changed
}

/// Every record, Chats first, after a sweep of gone checkouts.
pub(crate) fn records() -> Result<Vec<ProjectRecord>> {
    // The places a checkout can be on: this worker and its configured machines.
    let places = crate::people::machines::settings(
        crate::agents::master_start::config_path().map(ToOwned::to_owned),
    )
    .ok()
    .map(|settings| settings.projects.keys().cloned().collect::<Vec<_>>());
    records_in(
        &vendetta_protocol::state_directory(),
        now_ms(),
        places.as_deref(),
    )
}

fn records_in(dir: &Path, now: i64, places: Option<&[String]>) -> Result<Vec<ProjectRecord>> {
    let mut changed = false;
    let saved = update_in(dir, |saved| {
        changed = sweep(saved, now);
        // A machine no longer configured has no checkouts.
        if let Some(places) = places {
            for record in &mut saved.projects {
                let before = record.checkouts.len();
                record
                    .checkouts
                    .retain(|checkout| checkout.place == HOST || places.contains(&checkout.place));
                changed |= record.checkouts.len() != before;
            }
        }
        changed
    })?;
    if changed {
        forget_cached();
        publish();
    }
    let mut records = saved.projects;
    if !records.iter().any(|record| record.id == CHATS_ID) {
        records.push(chats_record());
    }
    records.sort_by_key(|record| record.id != CHATS_ID);
    Ok(records)
}

fn chats_record() -> ProjectRecord {
    ProjectRecord {
        id: CHATS_ID.into(),
        name: vendetta_protocol::CHATS.into(),
        default_place: HOST.into(),
        chats: true,
        ..ProjectRecord::default()
    }
}

/// What `project_set` changes; each field given is set.
pub(crate) struct Change<'a> {
    pub name: Option<&'a str>,
    pub default_place: Option<&'a str>,
}

/// Sets a record's name or default place: the record as it is now.
pub(crate) fn set(id: &str, change: &Change) -> Result<ProjectRecord> {
    let record = set_in(&vendetta_protocol::state_directory(), id, change)?;
    forget_cached();
    publish();
    Ok(record)
}

fn set_in(dir: &Path, id: &str, change: &Change) -> Result<ProjectRecord> {
    if let Some(name) = change.name {
        ensure!(
            !name.trim().is_empty()
                && name.len() <= MAX_NAME
                && !name.chars().any(char::is_control)
                && !name.contains('\0'),
            "Invalid project name"
        );
    }
    let mut result = Err(anyhow::anyhow!(
        "{}: no project has the id {id}",
        vendetta_protocol::rpc::projects::refusals::UNKNOWN
    ));
    update_in(dir, |saved| {
        if id == CHATS_ID && !saved.projects.iter().any(|record| record.id == CHATS_ID) {
            saved.projects.push(chats_record());
        }
        let clash = change.name.is_some_and(|name| {
            name.eq_ignore_ascii_case(vendetta_protocol::CHATS) && id != CHATS_ID
                || saved
                    .projects
                    .iter()
                    .any(|record| record.id != id && record.name.eq_ignore_ascii_case(name))
        });
        let Some(record) = saved.projects.iter_mut().find(|record| record.id == id) else {
            return false;
        };
        if clash {
            result = Err(anyhow::anyhow!("Another project is named that"));
            return false;
        }
        if record.chats && change.name.is_some() {
            result = Err(anyhow::anyhow!("Chats keeps its name"));
            return false;
        }
        if let Some(name) = change.name {
            record.name = name.trim().into();
        }
        if let Some(place) = change.default_place {
            record.default_place = place.into();
        }
        result = Ok(record.clone());
        true
    })?;
    result
}

/// Files what machine `place` reports of its projects (its own worker's
/// records, made this place's by `machines::places`): each checkout of it on
/// `place`, a record made for a project new here (by default on `place`),
/// and every other checkout on `place` forgotten, since the machine says
/// what it has.
pub(crate) fn merge_place(place: &str, reported: &[ProjectRecord]) -> Result<()> {
    if merge_in(
        &vendetta_protocol::state_directory(),
        place,
        reported,
        now_ms(),
    )? {
        forget_cached();
        publish();
    }
    Ok(())
}

fn merge_in(dir: &Path, place: &str, reported: &[ProjectRecord], now: i64) -> Result<bool> {
    ensure!(place != HOST, "A machine's checkouts are on its own place");
    let mut changed = false;
    update_in(dir, |saved| {
        for record in reported.iter().filter(|record| !record.chats) {
            let checkouts: Vec<Checkout> = record
                .checkouts
                .iter()
                .filter(|checkout| checkout.place == place)
                .take(MAX_CHECKOUTS)
                .cloned()
                .collect();
            if checkouts.is_empty() {
                continue;
            }
            if !saved.projects.iter().any(|known| known.id == record.id) {
                let name = free_name(saved, &record.id, &record.name);
                saved.projects.push(ProjectRecord {
                    id: record.id.clone(),
                    name,
                    default_place: place.into(),
                    created_ms: now,
                    ..ProjectRecord::default()
                });
                make_room(saved);
                changed = true;
            }
            let Some(known) = saved
                .projects
                .iter_mut()
                .find(|known| known.id == record.id)
            else {
                continue;
            };
            let mut mine: Vec<Checkout> = known
                .checkouts
                .iter()
                .filter(|checkout| checkout.place != place)
                .cloned()
                .collect();
            mine.extend(checkouts);
            mine.truncate(MAX_CHECKOUTS);
            if known.checkouts != mine {
                known.checkouts = mine;
                changed = true;
            }
        }
        // What it no longer reports, it no longer has.
        let ids: Vec<&str> = reported.iter().map(|record| record.id.as_str()).collect();
        for known in &mut saved.projects {
            if ids.contains(&known.id.as_str()) {
                continue;
            }
            let before = known.checkouts.len();
            known.checkouts.retain(|checkout| checkout.place != place);
            changed |= known.checkouts.len() != before;
        }
        changed
    })?;
    Ok(changed)
}

/// Each record's name by its id, read again at most every two seconds: what
/// a machine's wrapped entries show as their `project`.
pub(crate) fn name_of(id: &str) -> Option<String> {
    static NAMES: Mutex<Option<(HashMap<String, String>, Instant)>> = Mutex::new(None);
    let mut names = NAMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if names
        .as_ref()
        .is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(2))
    {
        let read = read(&vendetta_protocol::state_directory())
            .map(|saved| {
                saved
                    .projects
                    .into_iter()
                    .map(|record| (record.id, record.name))
                    .collect()
            })
            .unwrap_or_default();
        *names = Some((read, Instant::now()));
    }
    if id == CHATS_ID {
        return Some(vendetta_protocol::CHATS.into());
    }
    names.as_ref().and_then(|(names, _)| names.get(id).cloned())
}

/// Checks a place `project_set` may name: this worker, or one of its machines.
pub(crate) fn check_place(place: &str) -> Result<()> {
    if place == HOST {
        return Ok(());
    }
    let known =
        crate::people::machines::link::links().is_some_and(|links| links.get(place).is_some());
    if !known {
        bail!(
            "{}: no place is named {place}",
            vendetta_protocol::rpc::projects::refusals::PLACE_UNKNOWN
        );
    }
    Ok(())
}

fn update_in(dir: &Path, change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let mut saved = read(dir)?;
    if change(&mut saved) {
        let temporary = format!("{}.projects.tmp", vendetta_protocol::process::uuid()?);
        vendetta_protocol::write_state(dir, FILE, &temporary, &serde_json::to_vec(&saved)?)?;
    }
    Ok(saved)
}

fn read(dir: &Path) -> Result<Saved> {
    vendetta_protocol::load_state(
        dir,
        FILE,
        MAX_BYTES,
        "The saved projects exceed their size limit",
        "Invalid saved projects",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    #[test]
    fn worktrees_are_checkouts_of_one_record_and_namesakes_are_two() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let repo = base.join("a/api");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://git.example.dev/team/api.git",
            ],
        );
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "side", "../api-side"],
        );
        let (here, changed) = observe_in(&state, repo.join("src").to_str().unwrap(), 1).unwrap();
        assert!(changed);
        assert_eq!(here.id, "git:git.example.dev/team/api");
        assert_eq!(here.checkout.as_ref().unwrap().path, repo.to_str().unwrap());
        let (side, changed) =
            observe_in(&state, base.join("a/api-side").to_str().unwrap(), 2).unwrap();
        assert!(changed && side.id == here.id);
        // Seen again: nothing but a time changes.
        assert!(!observe_in(&state, repo.to_str().unwrap(), 3).unwrap().1);
        // Another repository of the same folder name is another project, named apart.
        let other = base.join("b/api");
        std::fs::create_dir_all(&other).unwrap();
        git(&other, &["init", "-q"]);
        git(
            &other,
            &["remote", "add", "origin", "git@github.com:else/api.git"],
        );
        observe_in(&state, other.to_str().unwrap(), 4).unwrap();
        let records = records_in(&state, 5, None).unwrap();
        assert_eq!(records[0].id, CHATS_ID);
        let names: Vec<_> = records
            .iter()
            .map(|r| (r.name.as_str(), r.checkouts.len()))
            .collect();
        assert_eq!(names, [("Chats", 0), ("api", 2), ("else/api", 1)]);
        // A folder in no repository is in Chats.
        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            observe_in(&state, plain.to_str().unwrap(), 6).unwrap().0,
            Located::chats()
        );
        // A worktree removed reads gone, and a folder in it still finds its project.
        std::fs::remove_dir_all(base.join("a/api-side")).unwrap();
        let records = records_in(&state, 7, None).unwrap();
        let api = records.iter().find(|r| r.name == "api").unwrap();
        assert_eq!(
            api.checkouts
                .iter()
                .filter(|c| c.state == CheckoutState::Gone)
                .count(),
            1
        );
        let (gone, _) =
            observe_in(&state, base.join("a/api-side/src").to_str().unwrap(), 8).unwrap();
        assert_eq!(gone.id, here.id);
        // A week later it is forgotten.
        let records = records_in(&state, 8 + GONE_FOR_MS, None).unwrap();
        assert_eq!(
            records
                .iter()
                .find(|r| r.name == "api")
                .unwrap()
                .checkouts
                .len(),
            1
        );
    }

    #[test]
    fn a_machine_files_its_checkouts_on_its_place_and_nothing_else() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let repo = temp.path().canonicalize().unwrap().join("api");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://git.example.dev/o/api.git",
            ],
        );
        let (host, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
        let on = |place: &str, path: &str| Checkout {
            place: place.into(),
            path: path.into(),
            seen_ms: 5,
            state: CheckoutState::Present,
        };
        let reported = |id: &str, name: &str, checkouts: Vec<Checkout>| ProjectRecord {
            id: id.into(),
            name: name.into(),
            checkouts,
            ..ProjectRecord::default()
        };
        let reports = vec![
            // The host's project, cloned in the machine too.
            reported(
                &host.id,
                "api",
                vec![on("lab", "/s/lab/api"), on("host", "/x")],
            ),
            // One only the machine has: named apart from the host's api.
            reported(
                "git:https://other.dev/o/api",
                "api",
                vec![on("lab", "/s/lab/other")],
            ),
            reported(CHATS_ID, "Chats", Vec::new()),
        ];
        assert!(merge_in(&state, "lab", &reports, 6).unwrap());
        assert!(!merge_in(&state, "lab", &reports, 7).unwrap());
        let records = records_in(&state, 8, None).unwrap();
        let api = records.iter().find(|r| r.id == host.id).unwrap();
        let places: Vec<&str> = api.checkouts.iter().map(|c| c.place.as_str()).collect();
        assert_eq!(places, ["host", "lab"]);
        assert_eq!(api.default_place, HOST);
        let other = records
            .iter()
            .find(|r| r.id == "git:https://other.dev/o/api")
            .unwrap();
        assert_eq!(
            (other.name.as_str(), other.default_place.as_str()),
            ("o/api", "lab")
        );
        // What it stops reporting goes; the host's own stay.
        assert!(merge_in(&state, "lab", &reports[..1], 9).unwrap());
        let records = records_in(&state, 10, None).unwrap();
        let other = records
            .iter()
            .find(|r| r.id == "git:https://other.dev/o/api")
            .unwrap();
        assert!(other.checkouts.is_empty());
        // A machine no longer configured keeps nothing.
        let records = records_in(&state, 12, Some(&[])).unwrap();
        assert!(
            records
                .iter()
                .all(|r| r.checkouts.iter().all(|c| c.place == HOST))
        );
        assert!(merge_in(&state, HOST, &reports, 11).is_err());
    }

    #[test]
    fn names_and_places_are_set_one_by_one() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        for name in ["one", "two"] {
            let repo = base.join(name);
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q"]);
            observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
        }
        let records = records_in(&state, 2, None).unwrap();
        let one = records.iter().find(|r| r.name == "one").unwrap().id.clone();
        let rename = |name| Change {
            name: Some(name),
            default_place: None,
        };
        assert!(set_in(&state, &one, &rename("two")).is_err());
        assert!(set_in(&state, &one, &rename("chats")).is_err());
        assert!(set_in(&state, &one, &rename("bad\nname")).is_err());
        assert_eq!(
            set_in(&state, &one, &rename("first")).unwrap().name,
            "first"
        );
        assert!(set_in(&state, CHATS_ID, &rename("x")).is_err());
        let placed = Change {
            name: None,
            default_place: Some("host"),
        };
        assert_eq!(
            set_in(&state, CHATS_ID, &placed).unwrap().default_place,
            HOST
        );
        assert!(
            set_in(&state, "git:nowhere/x", &placed)
                .unwrap_err()
                .to_string()
                .starts_with("project_unknown")
        );
    }
}
