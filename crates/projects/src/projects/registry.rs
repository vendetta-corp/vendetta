//! Projects as records (docs/dev/projects.md): every repository an agent of
//! this worker ran in is one, with each checkout or worktree it was seen in,
//! and Chats holds every cwd in no repository. Kept in `projects.json`.
//!
//! Where they are held is a [`Projects`] store: this worker's own
//! ([`Local`]), or, once it joined a coordinator, the coordinator's
//! ([`Coordinated`]), of which `projects.json` is the read-through cache: its
//! own checkouts are filed here first and sent up by [`sync`], the other
//! workers' come down with it. `locate` stays local in both: identity comes
//! from git files.

use super::identity;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event,
    rpc::coordinator::{
        COORDINATOR_UNREACHABLE, ProjectsSet, ProjectsSync, ProjectsSyncReply, WorkerPlace,
    },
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    projects: Vec<ProjectRecord>,
    /// Coordinated: this worker's name, as the coordinator last said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    me: String,
    /// Coordinated: the other workers' places, as last synced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    places: Vec<WorkerPlace>,
    /// Coordinated: each project's declared agents' bindings, as the
    /// coordinator holds them (`reconcile.rs` hands them over).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    bindings: serde_json::Map<String, serde_json::Value>,
    /// Coordinated: the workflows each project's file applies, by id, as
    /// the worker that runs it sent them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    workflows: BTreeMap<String, Vec<String>>,
}

/// Where a folder is: its project, and the checkout it is in (none in Chats).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    pub id: String,
    pub checkout: Option<CheckoutRef>,
    /// The branch its checkout has out, as `HEAD` named it when located.
    pub branch: Option<String>,
}

impl Located {
    fn chats() -> Self {
        Self {
            id: CHATS_ID.into(),
            checkout: None,
            branch: None,
        }
    }
}

struct Cache {
    folders: HashMap<String, (Located, Instant)>,
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

vendetta_instance::instance_local! {
    static PUBLISH: OnceLock<Publish> = OnceLock::new();
}
vendetta_instance::instance_local! {
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
}

/// How the worker announces a changed record; set once it serves.
pub fn install(publish: Publish) {
    let _ = PUBLISH.set(publish);
}

/// A change of this worker's own: announced, and sent up at the next sync.
fn publish() {
    want_sync();
    announce();
}

fn announce() {
    if let Some(publish) = PUBLISH.get() {
        publish(&Event::Projects);
    }
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// The project and checkout of `cwd` on this worker, the record made or the
/// checkout added when new. Cached for a while per folder.
pub fn locate(cwd: &str) -> Located {
    {
        let cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let folders = cache.as_ref().map(|cache| &cache.folders);
        if let Some((located, at)) = folders.and_then(|folders| folders.get(cwd))
            && at.elapsed() < FRESH
        {
            return located.clone();
        }
        // A process whose folder was removed keeps where it last was.
        if let Some(live) = removed(cwd)
            && let Some((located, _)) = folders.and_then(|folders| folders.get(live))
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

/// The path a process's removed working folder had: Linux names it with
/// " (deleted)" after. None for a folder that is there.
pub fn removed(cwd: &str) -> Option<&str> {
    if Path::new(cwd).exists() {
        return None;
    }
    cwd.strip_suffix(" (deleted)")
}

/// Whether `cwd` is gone: a removed process folder, or a path no longer there.
pub fn gone(cwd: &str) -> bool {
    !cwd.is_empty() && !Path::new(cwd).exists()
}

/// Reads `cwd`'s repository and files it: whether the records changed.
fn observe_in(dir: &Path, cwd: &str, now: i64) -> Result<(Located, bool)> {
    if vendetta_protocol::in_chats(cwd) {
        return Ok((Located::chats(), false));
    }
    let path = Path::new(removed(cwd).unwrap_or(cwd));
    // A folder that is gone is only in a checkout it was known in: walking
    // up from it would reach whatever repository holds its parents.
    if !path.exists() {
        let saved = read(dir)?;
        return Ok((
            known_checkout(&saved, path).unwrap_or_else(Located::chats),
            false,
        ));
    }
    let Some(root) = identity::root(path) else {
        return Ok((Located::chats(), false));
    };
    // A sandbox's repository here is its sandbox's own project.
    let id = vendetta_people::people::sandboxes::places::own_id_of_repository(&root.main_top())
        .unwrap_or_else(|| identity::id(&root, HOST));
    let top = root.top.to_string_lossy().into_owned();
    let base = root
        .main_top()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project")
        .to_owned();
    let worktree = root.top != root.main_top();
    let mut changed = false;
    update_in(dir, |saved| {
        let (write, new) = file(saved, &id, &base, &top, worktree, now);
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
            branch: identity::branch(&root),
        },
        changed,
    ))
}

fn known_checkout(saved: &Saved, path: &Path) -> Option<Located> {
    saved
        .projects
        .iter()
        .flat_map(|record| record.checkouts.iter().map(move |c| (record, c)))
        .filter(|(_, checkout)| checkout.own_host() && path.starts_with(&checkout.path))
        .max_by_key(|(_, checkout)| checkout.path.len())
        .map(|(record, checkout)| Located {
            id: record.id.clone(),
            checkout: Some(CheckoutRef {
                place: HOST.into(),
                path: checkout.path.clone(),
            }),
            branch: None,
        })
}

/// Files checkout `top` of project `id`, a linked worktree or not: the record
/// made, named from `base`, or the checkout added or seen again. Whether to
/// save, and whether anything but a time changed.
fn file(
    saved: &mut Saved,
    id: &str,
    base: &str,
    top: &str,
    worktree: bool,
    now: i64,
) -> (bool, bool) {
    let mut changed = false;
    if let Some((place, _)) = id
        .strip_prefix("local:")
        .and_then(|rest| rest.split_once(':'))
        .filter(|(place, _)| sandbox_own(id, place))
    {
        changed |= take_over(saved, id, top, place, now);
    }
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
        .find(|checkout| checkout.own_host() && checkout.path == top)
    {
        Some(checkout) => {
            if checkout.state != CheckoutState::Present || checkout.worktree != worktree {
                checkout.state = CheckoutState::Present;
                checkout.worktree = worktree;
                changed = true;
            }
            // Saved again now and then, so a gone one's week counts from about when it went.
            stale = now - checkout.seen_ms > SEEN_SAVED_MS;
            checkout.seen_ms = now;
        }
        None => {
            record.checkouts.push(Checkout {
                worker: String::new(),
                place: HOST.into(),
                path: top.into(),
                seen_ms: now,
                state: CheckoutState::Present,
                worktree,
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

/// Whether `id` is sandbox `place`'s own project (`sandboxes::places::own_id`).
fn sandbox_own(id: &str, place: &str) -> bool {
    place != HOST
        && id
            .strip_prefix("local:")
            .and_then(|rest| rest.strip_prefix(place))
            .is_some_and(|rest| rest.starts_with(':'))
}

/// The records a sandbox of their own took over ([`take_over`]) though no
/// folder here moved: one with no checkout anywhere whose own container
/// (`placing::own_container`, the sandbox named after it) has its own
/// project. Each goes unless `keeps` (the record, that project) says
/// something names it, the sandbox's project taking its name and colour. A
/// coordinator, which never sees a folder move, files a take-over so. The ids
/// gone.
pub fn taken_over(
    records: &mut Vec<ProjectRecord>,
    keeps: &dyn Fn(&ProjectRecord, &ProjectRecord) -> bool,
) -> Vec<String> {
    let mut gone = Vec::new();
    loop {
        let found = records.iter().enumerate().find_map(|(index, record)| {
            if record.chats || !record.checkouts.is_empty() {
                return None;
            }
            let sandbox = vendetta_protocol::sandbox_name(&record.name)?;
            let mut owners = records.iter().enumerate().filter(|(_, other)| {
                other.id != record.id && !other.chats && sandbox_own(&other.id, &sandbox)
            });
            let (owner, project) = owners.next()?;
            (owners.next().is_none() && !keeps(record, project)).then_some((index, owner))
        });
        let Some((index, owner)) = found else {
            return gone;
        };
        let record = records.remove(index);
        let owner = if owner > index { owner - 1 } else { owner };
        let free = !records
            .iter()
            .enumerate()
            .any(|(other, known)| other != owner && known.name.eq_ignore_ascii_case(&record.name));
        let project = &mut records[owner];
        if free {
            project.name = record.name;
        }
        project.color = record.color;
        gone.push(record.id);
    }
}

/// A sandbox made from folder `path` here, a project's checkout, is that
/// project moved into it ("Run in a Sandbox", #161): the folder is its own
/// project `id`'s now, on sandbox `place`, and a record it leaves with no
/// checkout anywhere goes, `id` taking its name and colour. Whether anything
/// changed.
fn take_over(saved: &mut Saved, id: &str, path: &str, place: &str, now: i64) -> bool {
    let mut changed = false;
    let mut left: Option<(String, u32)> = None;
    for record in saved
        .projects
        .iter_mut()
        .filter(|record| record.id != id && !record.chats)
    {
        let before = record.checkouts.len();
        record
            .checkouts
            .retain(|checkout| !(checkout.own_host() && checkout.path == path));
        if record.checkouts.len() != before {
            changed = true;
            if record.checkouts.is_empty() {
                left = Some((record.name.clone(), record.color));
            }
        }
    }
    let Some((name, color)) = left else {
        return changed;
    };
    saved
        .projects
        .retain(|record| record.chats || record.id == id || record.name != name);
    match saved.projects.iter_mut().find(|record| record.id == id) {
        Some(record) => {
            record.name = name;
            record.color = color;
        }
        None => saved.projects.push(ProjectRecord {
            id: id.into(),
            name,
            color,
            default_place: place.into(),
            created_ms: now,
            ..ProjectRecord::default()
        }),
    }
    true
}

/// Gives each sandbox's own project numbered after its sandbox (`home-2` of
/// sandbox `home`), a number only a record holding the name then gave it,
/// the sandbox's name once no record holds it. Whether any changed.
fn sandbox_names(records: &mut [ProjectRecord]) -> bool {
    let mut changed = false;
    for index in 0..records.len() {
        let Some(place) = records[index]
            .id
            .strip_prefix("local:")
            .and_then(|rest| rest.split_once(':'))
            .map(|(place, _)| place.to_owned())
            .filter(|place| place != HOST)
        else {
            continue;
        };
        let numbered = records[index]
            .name
            .strip_prefix(place.as_str())
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2));
        let free = !place.eq_ignore_ascii_case(vendetta_protocol::CHATS)
            && !records
                .iter()
                .any(|record| record.name.eq_ignore_ascii_case(&place));
        if numbered && free {
            records[index].name = place;
            changed = true;
        }
    }
    changed
}

/// A name no other record has: `base`, else the remote's `owner/repo`, else
/// numbered.
fn free_name(saved: &Saved, id: &str, base: &str) -> String {
    free_name_in(&saved.projects, id, base)
}

/// [`free_name`] among `records`.
pub fn free_name_in(records: &[ProjectRecord], id: &str, base: &str) -> String {
    let taken = |name: &str| {
        name.eq_ignore_ascii_case(vendetta_protocol::CHATS)
            || records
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
/// a week. One in the temporary folder `temp`, a test's or a scratch
/// clone's, is forgotten once gone. Whether anything changed.
fn sweep(saved: &mut Saved, now: i64, temp: &Path) -> bool {
    let mut changed = false;
    for record in &mut saved.projects {
        for checkout in &mut record.checkouts {
            if checkout.own_host()
                && checkout.state == CheckoutState::Present
                && !Path::new(&checkout.path).is_dir()
            {
                checkout.state = CheckoutState::Gone;
                changed = true;
            }
        }
        let before = record.checkouts.len();
        record.checkouts.retain(|checkout| {
            !checkout.own_host()
                || checkout.state == CheckoutState::Present
                || (now - checkout.seen_ms < GONE_FOR_MS
                    && !Path::new(&checkout.path).starts_with(temp))
        });
        changed |= record.checkouts.len() != before;
    }
    changed | drop_shadowed(&mut saved.projects)
}

/// Drops each gone checkout whose folder is present again, under any
/// record: a worktree reused, or a repository whose id moved. Whether any
/// went.
fn drop_shadowed(records: &mut [ProjectRecord]) -> bool {
    let present: BTreeSet<(String, String, String)> = records
        .iter()
        .flat_map(|record| &record.checkouts)
        .filter(|checkout| checkout.state == CheckoutState::Present)
        .map(|checkout| {
            (
                checkout.worker.clone(),
                checkout.place.clone(),
                checkout.path.clone(),
            )
        })
        .collect();
    let mut changed = false;
    for record in records {
        let before = record.checkouts.len();
        record.checkouts.retain(|checkout| {
            checkout.state == CheckoutState::Present
                || !present.contains(&(
                    checkout.worker.clone(),
                    checkout.place.clone(),
                    checkout.path.clone(),
                ))
        });
        changed |= record.checkouts.len() != before;
    }
    changed
}

/// Every record, Chats first, after a sweep of gone checkouts.
pub fn records() -> Result<Vec<ProjectRecord>> {
    // The places a checkout can be on: this worker and its configured sandboxes.
    let places = vendetta_people::people::sandboxes::settings(
        vendetta_base::config::running().map(ToOwned::to_owned),
    )
    .ok()
    .map(|settings| settings.projects.keys().cloned().collect::<Vec<_>>());
    records_in(
        &vendetta_protocol::state_directory(),
        now_ms(),
        places.as_deref(),
        coordinated(),
        Some(&named_elsewhere),
        &std::env::temp_dir(),
    )
}

/// Whether something keeps a project's record though it has no checkout:
/// its trust, or a schedule naming it. Kept when that cannot be read.
fn named_elsewhere(id: &str) -> bool {
    let trusted = super::file::trust().map_or(true, |trust| trust.projects.contains_key(id));
    trusted
        || vendetta_scheduler::snapshot().map_or(true, |snapshot| {
            snapshot.records.iter().any(|record| {
                record
                    .schedule
                    .placement
                    .as_ref()
                    .is_some_and(|placement| placement.project_id == id)
            })
        })
}

/// A record nothing points at: a `local:` project with no checkout left
/// anywhere, which no place can clone (a `git:` one, or a sandbox project
/// with its origin, can, so it stays).
pub fn unused(record: &ProjectRecord) -> bool {
    !record.chats
        && record.id.starts_with("local:")
        && record.origin.is_none()
        && record.checkouts.is_empty()
}

fn records_in(
    dir: &Path,
    now: i64,
    places: Option<&[String]>,
    coordinated: bool,
    named: Option<&dyn Fn(&str) -> bool>,
    temp: &Path,
) -> Result<Vec<ProjectRecord>> {
    let mut changed = false;
    let saved = update_in(dir, |saved| {
        changed = sweep(saved, now, temp);
        for record in &mut saved.projects {
            let before = record.checkouts.len();
            record.checkouts.retain(|checkout| {
                if !checkout.worker.is_empty() {
                    // Another worker's, kept only while this one is coordinated.
                    return coordinated;
                }
                // A sandbox no longer configured has no checkouts.
                checkout.place == HOST
                    || places.is_none_or(|places| places.contains(&checkout.place))
            });
            changed |= record.checkouts.len() != before;
        }
        if !coordinated && !(saved.places.is_empty() && saved.bindings.is_empty()) {
            saved.places.clear();
            saved.bindings.clear();
            changed = true;
        }
        // Alone, a record nothing names goes; coordinated, the
        // coordinator's records are kept as it holds them.
        if let Some(named) = named.filter(|_| !coordinated) {
            // The take-over first: an unused record it hands a name to would
            // otherwise go with its name, leaving the sandbox's `-2` (#185).
            changed |= !taken_over(&mut saved.projects, &|record, _| named(&record.id)).is_empty();
            let before = saved.projects.len();
            saved
                .projects
                .retain(|record| !unused(record) || named(&record.id));
            changed |= saved.projects.len() != before;
            changed |= sandbox_names(&mut saved.projects);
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

pub fn chats_record() -> ProjectRecord {
    ProjectRecord {
        id: CHATS_ID.into(),
        name: vendetta_protocol::CHATS.into(),
        default_place: HOST.into(),
        chats: true,
        ..ProjectRecord::default()
    }
}

/// What `project_set` changes; each field given is set.
pub struct Change<'a> {
    pub name: Option<&'a str>,
    pub default_place: Option<&'a str>,
}

fn set_in(dir: &Path, id: &str, change: &Change) -> Result<ProjectRecord> {
    let mut result = Err(anyhow::anyhow!(
        "{}: no project has the id {id}",
        vendetta_protocol::rpc::projects::refusals::UNKNOWN
    ));
    update_in(dir, |saved| {
        result = change_in(&mut saved.projects, id, change);
        result.is_ok()
    })?;
    result
}

/// Sets `change` on record `id` of `records`, as `project_set` may: the
/// record as it is now. The coordinator's records take it the same way.
pub fn change_in(
    records: &mut Vec<ProjectRecord>,
    id: &str,
    change: &Change,
) -> Result<ProjectRecord> {
    if let Some(name) = change.name {
        ensure!(
            !name.trim().is_empty()
                && name.len() <= MAX_NAME
                && !name.chars().any(char::is_control)
                && !name.contains('\0'),
            "Invalid project name"
        );
    }
    if id == CHATS_ID && !records.iter().any(|record| record.id == CHATS_ID) {
        records.push(chats_record());
    }
    let clash = change.name.is_some_and(|name| {
        name.eq_ignore_ascii_case(vendetta_protocol::CHATS) && id != CHATS_ID
            || records
                .iter()
                .any(|record| record.id != id && record.name.eq_ignore_ascii_case(name))
    });
    let Some(record) = records.iter_mut().find(|record| record.id == id) else {
        bail!(
            "{}: no project has the id {id}",
            vendetta_protocol::rpc::projects::refusals::UNKNOWN
        );
    };
    ensure!(!clash, "Another project is named that");
    ensure!(
        !(record.chats && change.name.is_some()),
        "Chats keeps its name"
    );
    if let Some(name) = change.name {
        record.name = name.trim().into();
    }
    if let Some(place) = change.default_place {
        record.default_place = place.into();
    }
    Ok(record.clone())
}

/// Files what sandbox `place` reports of its projects (its own worker's
/// records, made this place's by `sandboxes::places`): each checkout of it on
/// `place`, a record made for a project new here (by default on `place`),
/// and every other checkout on `place` forgotten, since the sandbox says
/// what it has.
pub fn merge_place(place: &str, reported: &[ProjectRecord], repo: Option<&str>) -> Result<()> {
    if merge_from(
        &vendetta_protocol::state_directory(),
        place,
        reported,
        repo,
        now_ms(),
    )? {
        forget_cached();
        publish();
    }
    Ok(())
}

#[cfg(test)]
fn merge_in(dir: &Path, place: &str, reported: &[ProjectRecord], now: i64) -> Result<bool> {
    merge_from(dir, place, reported, None, now)
}

/// [`merge_place`]: `repo`, the folder here the sandbox was made from, is
/// its own project's, which takes over the record that held it.
fn merge_from(
    dir: &Path,
    place: &str,
    reported: &[ProjectRecord],
    repo: Option<&str>,
    now: i64,
) -> Result<bool> {
    ensure!(place != HOST, "A sandbox's checkouts are on its own place");
    // One its own sweep keeps as gone, though present again, is not filed.
    let mut reported = reported.to_vec();
    drop_shadowed(&mut reported);
    let reported = reported.as_slice();
    let mut changed = false;
    update_in(dir, |saved| {
        if let Some(repo) = repo
            && let Some(own) = reported
                .iter()
                .find(|record| sandbox_own(&record.id, place))
        {
            changed |= take_over(saved, &own.id, repo, place, now);
        }
        for record in reported.iter().filter(|record| !record.chats) {
            let checkouts: Vec<Checkout> = record
                .checkouts
                .iter()
                .filter(|checkout| checkout.place == place)
                .take(MAX_CHECKOUTS)
                .cloned()
                .map(|checkout| Checkout {
                    worker: String::new(),
                    ..checkout
                })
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
                    origin: record.origin.clone(),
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
            if record.origin.is_some() && known.origin != record.origin {
                known.origin.clone_from(&record.origin);
                changed = true;
            }
            // A sandbox holds only its own project's clone: once it first
            // reports one, the project is a sandbox project, which runs
            // on its sandbox unless the owner picked another place since.
            let new_here = !known
                .checkouts
                .iter()
                .any(|checkout| checkout.place == place && checkout.worker.is_empty());
            if new_here && known.default_place == HOST {
                known.default_place = place.into();
                changed = true;
            }
            let mut mine: Vec<Checkout> = known
                .checkouts
                .iter()
                .filter(|checkout| checkout.place != place || !checkout.worker.is_empty())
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
            known
                .checkouts
                .retain(|checkout| checkout.place != place || !checkout.worker.is_empty());
            if known.checkouts.len() != before {
                changed = true;
                // A sandbox runs only its own project: one it no longer
                // holds runs here again.
                if known.default_place == place {
                    known.default_place = HOST.into();
                }
            }
        }
        changed
    })?;
    Ok(changed)
}

/// The name of the record `cwd` is in, which its repository's worktrees
/// share; Chats for a folder in no repository.
pub fn shown_name(cwd: &str) -> Option<String> {
    name_of(&locate(cwd).id)
}

/// Each record's name by its id, read again at most every two seconds: what
/// a sandbox's wrapped entries show as their `project`.
pub fn name_of(id: &str) -> Option<String> {
    vendetta_instance::instance_local! {
        static NAMES: Mutex<Option<(HashMap<String, String>, Instant)>> = Mutex::new(None);
    }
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

/// Checks a place `project_set` may name: this worker, or one of its sandboxes.
fn check_own_place(place: &str) -> Result<()> {
    if place == HOST {
        return Ok(());
    }
    let known = vendetta_people::people::sandboxes::link::links()
        .is_some_and(|links| links.get(place).is_some());
    if !known {
        bail!(
            "{}: no place is named {place}",
            vendetta_protocol::rpc::projects::refusals::PLACE_UNKNOWN
        );
    }
    Ok(())
}

/// Whether this worker joined a coordinator, which then holds the records.
pub fn coordinated() -> bool {
    vendetta_base::enrollment::enrolled()
}

/// Where the records are held. Both keep `projects.json` here and read it;
/// they differ in who may change a record and who runs a project's declared
/// agents.
pub trait Projects {
    /// Sets a record's name or default place: the record as it is now.
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord>;
    /// Checks a place `project_set` may name.
    fn check_place(&self, place: &str) -> Result<()>;
    /// Refuses, while the records' holder cannot be reached, a change only
    /// it may make (`project_set`, trusting a project file).
    fn writable(&self) -> Result<()>;
    /// Whether this worker runs project `id`'s declared agents: of all the
    /// workers with a checkout of it, exactly one.
    fn runs_declared(&self, id: &str) -> bool;
}

/// A worker alone: the records are its own.
pub struct Local;

/// A worker joined to a coordinator, which holds the records: changes go
/// there, refused `coordinator_unreachable` while it is down.
pub struct Coordinated;

/// This worker's store.
pub fn store() -> &'static dyn Projects {
    if coordinated() { &Coordinated } else { &Local }
}

impl Projects for Local {
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord> {
        let record = set_in(&vendetta_protocol::state_directory(), id, change)?;
        forget_cached();
        publish();
        Ok(record)
    }

    fn check_place(&self, place: &str) -> Result<()> {
        check_own_place(place)
    }

    fn writable(&self) -> Result<()> {
        Ok(())
    }

    fn runs_declared(&self, _id: &str) -> bool {
        true
    }
}

impl Projects for Coordinated {
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord> {
        let request = ProjectsSet {
            id: id.into(),
            name: change.name.map(str::to_owned),
            default_place: change.default_place.map(str::to_owned),
        };
        let answer =
            vendetta_base::link::coordinator_call("projects_set", serde_json::to_value(request)?)?;
        let record: ProjectRecord = serde_json::from_value(answer)?;
        update_in(&vendetta_protocol::state_directory(), |saved| {
            match saved
                .projects
                .iter_mut()
                .find(|known| known.id == record.id)
            {
                Some(known) => {
                    known.name = record.name.clone();
                    known.default_place = record.default_place.clone();
                }
                None => saved.projects.push(record.clone()),
            }
            true
        })?;
        forget_cached();
        announce();
        Ok(record)
    }

    fn check_place(&self, place: &str) -> Result<()> {
        if check_own_place(place).is_ok() {
            return Ok(());
        }
        // Another worker's, `WORKER` or `WORKER/SANDBOX`: the coordinator checks it.
        let worker = place.split('/').next().unwrap_or_default();
        let known = read(&vendetta_protocol::state_directory())
            .map(|saved| {
                saved
                    .places
                    .iter()
                    .any(|known| known.place.split('/').next() == Some(worker))
            })
            .unwrap_or(false);
        if !known {
            bail!(
                "{}: no place is named {place}",
                vendetta_protocol::rpc::projects::refusals::PLACE_UNKNOWN
            );
        }
        Ok(())
    }

    fn writable(&self) -> Result<()> {
        ensure!(
            vendetta_base::link::linked(),
            "{COORDINATOR_UNREACHABLE}: the coordinator holds the projects and cannot be reached"
        );
        Ok(())
    }

    fn runs_declared(&self, id: &str) -> bool {
        let Ok(saved) = read(&vendetta_protocol::state_directory()) else {
            return false;
        };
        let master = match vendetta_base::enrollment::master_place() {
            vendetta_base::enrollment::MasterPlace::Here => Some(saved.me.clone()),
            vendetta_base::enrollment::MasterPlace::Elsewhere(name) => Some(name),
            _ => None,
        };
        runs_declared_in(&saved, id, master.as_deref())
    }
}

/// Of the workers with a present checkout of `id` (this one by `saved.me`),
/// whether this one runs its declared agents: the Master's worker when it
/// has one, else the first by name. Read from the cache, so it holds while
/// the coordinator is down.
fn runs_declared_in(saved: &Saved, id: &str, master: Option<&str>) -> bool {
    let Some(record) = saved.projects.iter().find(|record| record.id == id) else {
        return false;
    };
    let mut workers: Vec<&str> = record
        .checkouts
        .iter()
        .filter(|checkout| checkout.state == CheckoutState::Present)
        .map(|checkout| {
            if checkout.worker.is_empty() {
                saved.me.as_str()
            } else {
                checkout.place.split('/').next().unwrap_or_default()
            }
        })
        .collect();
    workers.sort_unstable();
    workers.dedup();
    let mine = record
        .checkouts
        .iter()
        .any(|checkout| checkout.worker.is_empty() && checkout.state == CheckoutState::Present);
    if !mine || saved.me.is_empty() {
        // Not yet told its own name: only the Master's worker, told it is.
        return mine && master.is_some_and(|master| master == saved.me && !master.is_empty());
    }
    match master.filter(|master| workers.contains(master)) {
        Some(master) => master == saved.me,
        None => workers.first() == Some(&saved.me.as_str()),
    }
}

/// The other workers' places, as last synced: none while alone.
pub fn fleet_places() -> Vec<WorkerPlace> {
    if !coordinated() {
        return Vec::new();
    }
    read(&vendetta_protocol::state_directory())
        .map(|saved| saved.places)
        .unwrap_or_default()
}

/// Each project's bindings as the coordinator holds them, by id: none while alone.
pub fn bindings() -> serde_json::Map<String, serde_json::Value> {
    if !coordinated() {
        return serde_json::Map::new();
    }
    read(&vendetta_protocol::state_directory())
        .map(|saved| saved.bindings)
        .unwrap_or_default()
}

/// The workflows each project's file applies, by id, as the coordinator
/// holds them: none while alone.
pub(crate) fn shared_workflows() -> BTreeMap<String, Vec<String>> {
    if !coordinated() {
        return BTreeMap::new();
    }
    read(&vendetta_protocol::state_directory())
        .map(|saved| saved.workflows)
        .unwrap_or_default()
}

/// Sends the workflows project `id`'s file applies to the coordinator, and
/// keeps them as sent.
pub(crate) fn share_workflows(id: &str, workflows: Vec<String>) -> Result<()> {
    let request = vendetta_protocol::rpc::coordinator::ProjectsWorkflows {
        id: id.into(),
        workflows: workflows.clone(),
    };
    vendetta_base::link::coordinator_call("projects_workflows", serde_json::to_value(request)?)?;
    update_in(&vendetta_protocol::state_directory(), |saved| {
        if workflows.is_empty() {
            saved.workflows.remove(id);
        } else {
            saved.workflows.insert(id.into(), workflows);
        }
        true
    })?;
    Ok(())
}

/// This worker's name, as the coordinator last said: empty before then.
pub fn me() -> String {
    read(&vendetta_protocol::state_directory())
        .map(|saved| saved.me)
        .unwrap_or_default()
}

/// Sends project `id`'s bindings to the coordinator, and keeps them as sent.
pub(crate) fn share_bindings(id: &str, agents: Vec<serde_json::Value>) -> Result<()> {
    let request = vendetta_protocol::rpc::coordinator::ProjectsBindings {
        id: id.into(),
        agents: agents.clone(),
    };
    vendetta_base::link::coordinator_call("projects_bindings", serde_json::to_value(request)?)?;
    update_in(&vendetta_protocol::state_directory(), |saved| {
        if agents.is_empty() {
            saved.bindings.remove(id);
        } else {
            saved
                .bindings
                .insert(id.into(), serde_json::Value::Array(agents));
        }
        true
    })?;
    Ok(())
}

vendetta_instance::instance_local! {
    static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
}

/// Asks for a sync at the link's next pass: this worker's records changed,
/// the coordinator's did, or the link came up.
pub fn want_sync() {
    WANTED.store(true, std::sync::atomic::Ordering::Release);
}

/// Whether a sync was asked for since the last time this said so.
pub fn sync_wanted() -> bool {
    WANTED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// The places this worker runs agents on: `host`, and its sandboxes.
fn own_places() -> Vec<WorkerPlace> {
    let mut places = vec![WorkerPlace {
        place: HOST.into(),
        worker: String::new(),
        os: std::env::consts::OS.into(),
        tags: vendetta_base::config::load_current()
            .map(|config| config.worker.tags)
            .unwrap_or_default(),
    }];
    places.extend(
        vendetta_people::people::sandboxes::project_file::places()
            .into_iter()
            .map(|sandbox| WorkerPlace {
                place: sandbox.name,
                worker: String::new(),
                os: sandbox.os,
                tags: sandbox.tags,
            }),
    );
    places
}

/// Files this worker's records with the coordinator's through `call`, and
/// keeps what it answers: every record, the other workers' places, and the
/// project-file trust.
pub fn sync(call: &dyn Fn(&str, serde_json::Value) -> Result<serde_json::Value>) -> Result<()> {
    let dir = vendetta_protocol::state_directory();
    let saved = read(&dir)?;
    let records = saved
        .projects
        .iter()
        .filter(|record| !record.chats)
        .filter_map(|record| {
            let own: Vec<Checkout> = record
                .checkouts
                .iter()
                .filter(|checkout| checkout.worker.is_empty())
                .cloned()
                .collect();
            (!own.is_empty()).then(|| ProjectRecord {
                checkouts: own,
                ..record.clone()
            })
        })
        .collect();
    let request = ProjectsSync {
        records,
        places: own_places(),
        trust: super::file::trust_shared()?,
    };
    let reply: ProjectsSyncReply =
        serde_json::from_value(call("projects_sync", serde_json::to_value(request)?)?)?;
    let trust = reply.trust.clone();
    let changed = adopt_in(&dir, reply)?;
    let trusted = super::file::adopt_trust(trust)?;
    if changed {
        forget_cached();
        announce();
    } else if trusted {
        announce();
    }
    Ok(())
}

/// Keeps the coordinator's answer: each record's name and place as it holds
/// them, the other workers' checkouts as it has them, and this worker's own
/// as filed here. A record it no longer holds goes, unless this worker has a
/// checkout of it, which the next sync files. Whether anything changed.
fn adopt_in(dir: &Path, reply: ProjectsSyncReply) -> Result<bool> {
    let mut changed = false;
    update_in(dir, |saved| {
        let before = saved.clone();
        let held: BTreeSet<String> = reply.records.iter().map(|r| r.id.clone()).collect();
        saved.projects.retain(|known| {
            known.chats
                || held.contains(&known.id)
                || known.checkouts.iter().any(|c| c.worker.is_empty())
        });
        for theirs in reply.records {
            match saved
                .projects
                .iter_mut()
                .find(|known| known.id == theirs.id)
            {
                Some(known) => {
                    known.name = theirs.name;
                    known.default_place = theirs.default_place;
                    known.created_ms = theirs.created_ms;
                    known
                        .checkouts
                        .retain(|checkout| checkout.worker.is_empty());
                    known.checkouts.extend(
                        theirs
                            .checkouts
                            .into_iter()
                            .filter(|checkout| !checkout.worker.is_empty()),
                    );
                }
                None => saved.projects.push(theirs),
            }
        }
        saved.me = reply.me;
        saved.places = reply.places;
        saved.bindings = reply.bindings;
        saved.workflows = reply.workflows;
        changed = *saved != before;
        changed
    })?;
    Ok(changed)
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

/// The saved projects, parsed again only when the file changes: listings
/// locate every cwd they show here.
fn read(dir: &Path) -> Result<Saved> {
    vendetta_instance::instance_local! {
        static SAVED: vendetta_protocol::StateCache<Saved> = vendetta_protocol::StateCache::new();
    }
    SAVED.load(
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
        let output = vendetta_instance::command("git")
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

    /// A temporary folder no test's checkouts are in.
    fn no_temp() -> &'static Path {
        Path::new("/no-temp")
    }

    #[test]
    fn a_gone_checkout_in_the_temporary_folder_goes_at_once_and_its_record_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let (scratch, kept) = (base.join("scratch/site"), base.join("kept/site"));
        for repo in [&scratch, &kept] {
            std::fs::create_dir_all(repo).unwrap();
            git(repo, &["init", "-q"]);
            observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
        }
        let named = |_: &str| false;
        std::fs::remove_dir_all(&scratch).unwrap();
        std::fs::remove_dir_all(&kept).unwrap();
        // Only `scratch` is in the temporary folder: it goes; `kept`, gone
        // as an unmounted disk's would be, waits its week.
        let records =
            records_in(&state, 2, None, false, Some(&named), &base.join("scratch")).unwrap();
        let paths: Vec<_> = records
            .iter()
            .flat_map(|r| {
                r.checkouts
                    .iter()
                    .map(|c| (c.path.clone(), c.state.clone()))
            })
            .collect();
        assert_eq!(
            paths,
            [(kept.to_string_lossy().into_owned(), CheckoutState::Gone)]
        );
        assert_eq!(records.len(), 2, "Chats and kept's project: {records:?}");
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
        // The worktree is marked one, so starts take the main checkout.
        let checkouts = &read(&state).unwrap().projects[0].checkouts;
        let worktrees: Vec<bool> = checkouts.iter().map(|c| c.worktree).collect();
        assert_eq!(worktrees, [false, true]);
        // Another repository of the same folder name is another project, named apart.
        let other = base.join("b/api");
        std::fs::create_dir_all(&other).unwrap();
        git(&other, &["init", "-q"]);
        git(
            &other,
            &["remote", "add", "origin", "git@github.com:else/api.git"],
        );
        observe_in(&state, other.to_str().unwrap(), 4).unwrap();
        let records = records_in(&state, 5, None, false, None, no_temp()).unwrap();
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
        let records = records_in(&state, 7, None, false, None, no_temp()).unwrap();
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
        // A process's removed folder, as Linux names it, keeps its project
        // and never reaches a repository holding its parents.
        git(&base, &["init", "-q"]);
        let removed = format!("{} (deleted)", base.join("a/api-side").display());
        let (gone, changed) = observe_in(&state, &removed, 8).unwrap();
        assert_eq!(gone.id, here.id);
        assert!(!changed);
        let unknown = format!("{} (deleted)", base.join("a/elsewhere").display());
        assert_eq!(observe_in(&state, &unknown, 8).unwrap().0, Located::chats());
        let parent = base.to_string_lossy().into_owned();
        assert!(
            read(&state)
                .unwrap()
                .projects
                .iter()
                .all(|record| record.checkouts.iter().all(|c| c.path != parent))
        );
        // A week later it is forgotten.
        let records = records_in(&state, 8 + GONE_FOR_MS, None, false, None, no_temp()).unwrap();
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
    fn a_sandbox_files_its_checkouts_on_its_place_and_nothing_else() {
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
            worker: String::new(),
            place: place.into(),
            path: path.into(),
            seen_ms: 5,
            state: CheckoutState::Present,
            worktree: false,
        };
        let reported = |id: &str, name: &str, checkouts: Vec<Checkout>| ProjectRecord {
            id: id.into(),
            name: name.into(),
            checkouts,
            ..ProjectRecord::default()
        };
        let reports = vec![
            // The host's project, cloned in its sandbox: a sandbox project now.
            reported(
                &host.id,
                "api",
                vec![on("lab", "/s/lab/api"), on("host", "/x")],
            ),
            // One only the sandbox has: named apart from the host's api.
            reported(
                "git:https://other.dev/o/api",
                "api",
                vec![on("lab", "/s/lab/other")],
            ),
            reported(CHATS_ID, "Chats", Vec::new()),
        ];
        assert!(merge_in(&state, "lab", &reports, 6).unwrap());
        assert!(!merge_in(&state, "lab", &reports, 7).unwrap());
        let records = records_in(&state, 8, None, false, None, no_temp()).unwrap();
        let api = records.iter().find(|r| r.id == host.id).unwrap();
        let places: Vec<&str> = api.checkouts.iter().map(|c| c.place.as_str()).collect();
        assert_eq!(places, ["host", "lab"]);
        assert_eq!(api.default_place, "lab");
        // The owner's pick after that stays, as the sandbox reports again.
        set_in(
            &state,
            &host.id,
            &Change {
                name: None,
                default_place: Some(HOST),
            },
        )
        .unwrap();
        merge_in(&state, "lab", &reports, 7).unwrap();
        let records = records_in(&state, 8, None, false, None, no_temp()).unwrap();
        let api = records.iter().find(|r| r.id == host.id).unwrap();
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
        let records = records_in(&state, 10, None, false, None, no_temp()).unwrap();
        let other = records
            .iter()
            .find(|r| r.id == "git:https://other.dev/o/api")
            .unwrap();
        assert!(other.checkouts.is_empty());
        // A sandbox runs only its own project: one it no longer holds runs here.
        assert_eq!(other.default_place, HOST);
        // A sandbox no longer configured keeps nothing.
        let records = records_in(&state, 12, Some(&[]), false, None, no_temp()).unwrap();
        assert!(
            records
                .iter()
                .all(|r| r.checkouts.iter().all(|c| c.place == HOST))
        );
        assert!(merge_in(&state, HOST, &reports, 11).is_err());
    }

    /// "Run in a Sandbox" on a project's checkout moves the project into a
    /// sandbox of its own (#161): the sandbox's own project takes the name
    /// and colour of the record it emptied, which goes, whether the sandbox
    /// reports first or the folder is seen here first. A record that keeps
    /// another checkout stays, and so does its name.
    #[test]
    fn a_project_run_in_a_sandbox_keeps_its_name() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let api = |checkouts: &[&str]| ProjectRecord {
            id: "git:h.dev/o/api".into(),
            name: "api".into(),
            color: 5,
            checkouts: checkouts
                .iter()
                .map(|path| Checkout {
                    place: HOST.into(),
                    path: (*path).into(),
                    seen_ms: 1,
                    state: CheckoutState::Present,
                    ..Checkout::default()
                })
                .collect(),
            ..ProjectRecord::default()
        };
        let own = ProjectRecord {
            id: "local:api:00ff".into(),
            name: "api".into(),
            checkouts: vec![Checkout {
                place: "api".into(),
                path: "/s/api/api".into(),
                seen_ms: 2,
                state: CheckoutState::Present,
                ..Checkout::default()
            }],
            ..ProjectRecord::default()
        };
        let named = |state: &Path| -> Vec<(String, String, u32)> {
            records_in(state, 3, None, false, None, no_temp())
                .unwrap()
                .into_iter()
                .filter(|record| !record.chats)
                .map(|record| (record.id, record.name, record.color))
                .collect()
        };
        // The sandbox reports first.
        update_in(&state, |saved| {
            saved.projects = vec![api(&["/h/api"])];
            true
        })
        .unwrap();
        assert!(merge_from(&state, "api", std::slice::from_ref(&own), Some("/h/api"), 2).unwrap());
        assert_eq!(named(&state), [("local:api:00ff".into(), "api".into(), 5)]);
        let records = records_in(&state, 3, None, false, None, no_temp()).unwrap();
        let moved = records.iter().find(|r| r.id == "local:api:00ff").unwrap();
        assert_eq!(moved.default_place, "api");
        // The folder is seen here first.
        let state = temp.path().join("seen");
        update_in(&state, |saved| {
            saved.projects = vec![api(&["/h/api"])];
            true
        })
        .unwrap();
        update_in(&state, |saved| {
            file(saved, "local:api:00ff", "api", "/h/api", false, 2).0
        })
        .unwrap();
        merge_from(&state, "api", std::slice::from_ref(&own), Some("/h/api"), 2).unwrap();
        assert_eq!(named(&state), [("local:api:00ff".into(), "api".into(), 5)]);
        // A record with another checkout here keeps it and its name.
        let state = temp.path().join("kept");
        update_in(&state, |saved| {
            saved.projects = vec![api(&["/h/api", "/h/api-2"])];
            true
        })
        .unwrap();
        merge_from(&state, "api", &[own], Some("/h/api"), 2).unwrap();
        let names: Vec<(String, String)> = named(&state)
            .into_iter()
            .map(|(id, name, _)| (id, name))
            .collect();
        assert_eq!(
            names,
            [
                ("git:h.dev/o/api".into(), "api".into()),
                ("local:api:00ff".into(), "api-2".into())
            ]
        );
    }

    #[test]
    fn a_sandbox_of_a_repository_checked_out_here_is_its_own_project() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let repo = temp.path().canonicalize().unwrap().join("company");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://git.example.dev/o/company.git",
            ],
        );
        let (host, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
        let on_lab = |path: &str| Checkout {
            place: "lab".into(),
            path: path.into(),
            seen_ms: 5,
            state: CheckoutState::Present,
            ..Checkout::default()
        };
        // As before: the sandbox's clone filed under the repository's record.
        let before = ProjectRecord {
            id: host.id.clone(),
            name: "company".into(),
            checkouts: vec![on_lab("/s/lab/lab")],
            ..ProjectRecord::default()
        };
        merge_in(&state, "lab", &[before], 2).unwrap();
        let records = records_in(&state, 3, None, false, None, no_temp()).unwrap();
        let company = records.iter().find(|r| r.id == host.id).unwrap();
        assert_eq!(company.default_place, "lab");
        // Now it reports its own project: the two list apart.
        let own = ProjectRecord {
            id: "local:lab:00ff".into(),
            name: "lab".into(),
            checkouts: vec![on_lab("/s/lab/lab")],
            origin: Some("https://git.example.dev/o/company".into()),
            ..ProjectRecord::default()
        };
        assert!(merge_in(&state, "lab", &[own], 4).unwrap());
        let records = records_in(&state, 5, None, false, None, no_temp()).unwrap();
        let company = records.iter().find(|r| r.id == host.id).unwrap();
        let places: Vec<&str> = company.checkouts.iter().map(|c| c.place.as_str()).collect();
        assert_eq!(places, [HOST]);
        assert_eq!(company.default_place, HOST);
        let lab = records.iter().find(|r| r.id == "local:lab:00ff").unwrap();
        assert_eq!(
            (lab.name.as_str(), lab.default_place.as_str()),
            ("lab", "lab")
        );
        let places: Vec<&str> = lab.checkouts.iter().map(|c| c.place.as_str()).collect();
        assert_eq!(places, ["lab"]);
        // Its sandbox gone, it stays by its origin, which can make it again.
        let records = records_in(&state, 6, Some(&[]), false, None, no_temp()).unwrap();
        let lab = records.iter().find(|r| r.id == "local:lab:00ff").unwrap();
        assert!(lab.checkouts.is_empty());
        assert_eq!(
            lab.origin.as_deref(),
            Some("https://git.example.dev/o/company")
        );
    }

    #[test]
    fn a_coordinated_cache_keeps_its_own_checkouts_and_takes_the_others() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let repo = base.join("api");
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
        let (here, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
        let theirs = Checkout {
            worker: "bbbb".into(),
            place: "beta".into(),
            path: "/b/api".into(),
            seen_ms: 2,
            state: CheckoutState::Present,
            worktree: false,
        };
        let reply = ProjectsSyncReply {
            me: "alpha".into(),
            records: vec![ProjectRecord {
                id: here.id.clone(),
                name: "web".into(),
                default_place: "beta".into(),
                checkouts: vec![theirs.clone()],
                ..ProjectRecord::default()
            }],
            places: vec![WorkerPlace {
                place: "beta".into(),
                worker: "bbbb".into(),
                os: "linux".into(),
                tags: Vec::new(),
            }],
            trust: Default::default(),
            bindings: Default::default(),
            workflows: Default::default(),
        };
        assert!(adopt_in(&state, reply.clone()).unwrap());
        assert!(!adopt_in(&state, reply).unwrap());
        let records = records_in(&state, 3, Some(&[]), true, None, no_temp()).unwrap();
        let api = records.iter().find(|r| r.id == here.id).unwrap();
        assert_eq!(
            (api.name.as_str(), api.default_place.as_str()),
            ("web", "beta")
        );
        assert_eq!(api.checkouts.len(), 2);
        assert!(api.checkouts.contains(&theirs));
        // One worker runs its declared agents: the Master's when it has a
        // checkout, else the first by name.
        let saved = read(&state).unwrap();
        assert!(runs_declared_in(&saved, &here.id, None));
        assert!(!runs_declared_in(&saved, &here.id, Some("beta")));
        assert!(runs_declared_in(&saved, &here.id, Some("gamma")));
        let mut renamed = saved.clone();
        renamed.me = "zeta".into();
        assert!(!runs_declared_in(&renamed, &here.id, None));
        assert!(runs_declared_in(&renamed, &here.id, Some("zeta")));
        // Alone again: the others' checkouts and places go.
        let records = records_in(&state, 4, Some(&[]), false, None, no_temp()).unwrap();
        let api = records.iter().find(|r| r.id == here.id).unwrap();
        assert!(api.checkouts.iter().all(|c| c.worker.is_empty()));
        assert!(read(&state).unwrap().places.is_empty());
    }

    #[test]
    fn a_local_record_with_no_checkout_left_goes_unless_something_names_it() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let on = |path: &str| Checkout {
            place: "lab".into(),
            path: path.into(),
            seen_ms: 5,
            state: CheckoutState::Present,
            worker: String::new(),
            worktree: false,
        };
        let reported = |id: &str, checkouts: Vec<Checkout>| ProjectRecord {
            id: id.into(),
            name: id.rsplit(':').next().unwrap().into(),
            checkouts,
            ..ProjectRecord::default()
        };
        let reports = vec![
            reported("local:host:aaaa", vec![on("/s/lab/a")]),
            reported("local:host:bbbb", vec![on("/s/lab/b")]),
            reported("git:git.example.dev/o/c", vec![on("/s/lab/c")]),
        ];
        assert!(merge_in(&state, "lab", &reports, 6).unwrap());
        // The sandbox goes: none of them has a checkout left.
        let named = |id: &str| id == "local:host:bbbb";
        let records = records_in(&state, 8, Some(&[]), false, Some(&named), no_temp()).unwrap();
        let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
        // The unnamed local one goes; a named one stays, and a git one,
        // which a launch can clone, stays too.
        assert!(!ids.contains(&"local:host:aaaa"), "{ids:?}");
        assert!(ids.contains(&"local:host:bbbb"), "{ids:?}");
        assert!(ids.contains(&"git:git.example.dev/o/c"), "{ids:?}");
        assert!(ids.contains(&CHATS_ID), "{ids:?}");
    }

    #[test]
    fn a_gone_checkout_present_again_goes_at_once_and_its_emptied_record_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let repo = base.join("home");
        std::fs::create_dir_all(&repo).unwrap();
        let path = repo.to_str().unwrap();
        let at = |state: CheckoutState, worktree: bool| Checkout {
            worker: String::new(),
            place: HOST.into(),
            path: path.into(),
            seen_ms: 5,
            state,
            worktree,
        };
        let record = |id: &str, name: &str, checkouts: Vec<Checkout>| ProjectRecord {
            id: id.into(),
            name: name.into(),
            checkouts,
            ..ProjectRecord::default()
        };
        // The folder's id moved (`local:host:old`, gone there), and it was a
        // worktree once (gone, under its record now).
        let saved = Saved {
            projects: vec![
                record(
                    "local:host:old",
                    "home",
                    vec![at(CheckoutState::Gone, false)],
                ),
                record(
                    "local:host:new",
                    "home-2",
                    vec![
                        at(CheckoutState::Present, false),
                        at(CheckoutState::Gone, true),
                    ],
                ),
            ],
            ..Saved::default()
        };
        update_in(&state, |stored| {
            *stored = saved;
            true
        })
        .unwrap();
        let named = |_: &str| false;
        let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
        let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
        assert!(!ids.contains(&"local:host:old"), "{ids:?}");
        let new = records.iter().find(|r| r.id == "local:host:new").unwrap();
        assert_eq!(new.checkouts, [at(CheckoutState::Present, false)]);

        // A sandbox's report keeping one gone, though present again, files
        // only the present one.
        let on_lab = |state: CheckoutState, worktree: bool| Checkout {
            place: "lab".into(),
            ..at(state, worktree)
        };
        let reports = vec![record(
            "local:host:lab",
            "lab",
            vec![
                on_lab(CheckoutState::Present, false),
                on_lab(CheckoutState::Gone, true),
            ],
        )];
        assert!(merge_in(&state, "lab", &reports, 7).unwrap());
        let saved = read(&state).unwrap();
        let lab = saved
            .projects
            .iter()
            .find(|r| r.id == "local:host:lab")
            .unwrap();
        assert_eq!(lab.checkouts, [on_lab(CheckoutState::Present, false)]);
    }

    #[test]
    fn a_coordinated_cache_drops_a_record_the_coordinator_no_longer_holds() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let own = Checkout {
            worker: String::new(),
            place: HOST.into(),
            path: "/h/mine".into(),
            seen_ms: 5,
            state: CheckoutState::Present,
            worktree: false,
        };
        let theirs = Checkout {
            worker: "bbbb".into(),
            place: "beta".into(),
            path: "/b/gone".into(),
            ..own.clone()
        };
        let record = |id: &str, checkouts: Vec<Checkout>| ProjectRecord {
            id: id.into(),
            name: id.into(),
            checkouts,
            ..ProjectRecord::default()
        };
        update_in(&state, |saved| {
            saved.projects = vec![
                record("local:host:mine", vec![own.clone()]),
                record("local:beta:dropped", vec![theirs.clone()]),
                record("local:beta:empty", Vec::new()),
            ];
            true
        })
        .unwrap();
        let reply = ProjectsSyncReply {
            me: "alpha".into(),
            records: Vec::new(),
            places: Vec::new(),
            trust: Default::default(),
            bindings: Default::default(),
            workflows: Default::default(),
        };
        assert!(adopt_in(&state, reply).unwrap());
        // Its own, not yet filed, stays for the next sync to file.
        let ids: Vec<String> = read(&state)
            .unwrap()
            .projects
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["local:host:mine"]);
    }

    #[test]
    fn a_record_its_own_sandbox_took_over_goes_unless_something_names_it() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let record = |id: &str, name: &str, color: u32, place: Option<&str>| ProjectRecord {
            id: id.into(),
            name: name.into(),
            color,
            checkouts: place
                .map(|place| Checkout {
                    worker: String::new(),
                    place: place.into(),
                    path: format!("/s/{place}/{name}"),
                    seen_ms: 5,
                    state: CheckoutState::Present,
                    worktree: false,
                })
                .into_iter()
                .collect(),
            ..ProjectRecord::default()
        };
        let projects = vec![
            // Its folder moved into sandbox `home` before the take-over could
            // see it: no checkout left anywhere.
            record("git:git.example.dev/o/home", "Home", 3, None),
            record("local:home:aaaa", "home-2", 0, Some("home")),
            // Another sandbox's, and one whose name no sandbox has.
            record("git:git.example.dev/o/api", "api", 4, None),
            record("local:api:bbbb", "api-2", 0, Some("api")),
            record("git:git.example.dev/o/web", "web", 5, None),
        ];
        update_in(&state, |saved| {
            saved.projects = projects;
            true
        })
        .unwrap();
        let named = |id: &str| id == "git:git.example.dev/o/api";
        let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
        let by_id = |id: &str| records.iter().find(|r| r.id == id);
        assert!(by_id("git:git.example.dev/o/home").is_none(), "{records:?}");
        let home = by_id("local:home:aaaa").unwrap();
        assert_eq!((home.name.as_str(), home.color), ("Home", 3));
        // Trusted or scheduled: it stays, and so do the names.
        assert_eq!(by_id("local:api:bbbb").unwrap().name, "api-2");
        assert!(by_id("git:git.example.dev/o/api").is_some());
        assert!(by_id("git:git.example.dev/o/web").is_some());
    }

    #[test]
    fn a_sandbox_project_keeps_its_name_when_the_record_it_took_over_was_unused() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap().join("state");
        let record = |id: &str, name: &str, color: u32, place: Option<&str>| ProjectRecord {
            id: id.into(),
            name: name.into(),
            color,
            checkouts: place
                .map(|place| Checkout {
                    worker: String::new(),
                    place: place.into(),
                    path: format!("/s/{place}"),
                    seen_ms: 5,
                    state: CheckoutState::Present,
                    worktree: false,
                })
                .into_iter()
                .collect(),
            ..ProjectRecord::default()
        };
        update_in(&state, |saved| {
            saved.projects = vec![
                // The host's record of the folder the sandbox was made from,
                // a local one with no checkout left: unused.
                record("local:host:2e60", "sandbox-a", 7, None),
                record("local:sandbox-a:b99f", "sandbox-a-2", 0, Some("sandbox-a")),
                // Its old record already gone: the number goes all the same.
                record("local:sandbox-b:c0de", "sandbox-b-2", 0, Some("sandbox-b")),
                // A record holding the name keeps it; one the owner named stays.
                record("git:git.example.dev/o/api", "api", 4, Some("host")),
                record("local:api:d00d", "api-2", 0, Some("api")),
                record("local:web:e00e", "Storefront", 0, Some("web")),
            ];
            true
        })
        .unwrap();
        let named = |_: &str| false;
        let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
        let by_id = |id: &str| records.iter().find(|r| r.id == id);
        assert!(by_id("local:host:2e60").is_none(), "{records:?}");
        let own = by_id("local:sandbox-a:b99f").unwrap();
        assert_eq!((own.name.as_str(), own.color), ("sandbox-a", 7));
        assert_eq!(by_id("local:sandbox-b:c0de").unwrap().name, "sandbox-b");
        assert_eq!(by_id("local:api:d00d").unwrap().name, "api-2");
        assert_eq!(by_id("local:web:e00e").unwrap().name, "Storefront");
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
        let records = records_in(&state, 2, None, false, None, no_temp()).unwrap();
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
