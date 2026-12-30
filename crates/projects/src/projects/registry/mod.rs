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

mod records;
mod store;
#[cfg(test)]
mod tests;

pub use records::{Change, change_in, free_name_in, merge_place, records, taken_over, unused};
pub use store::{
    Coordinated, Local, Projects, bindings, bindings_elsewhere, contained, coordinated,
    fleet_places, made, me, name, runs, store, sync, sync_wanted, want_sync,
};
pub(crate) use store::{share_bindings, share_workflows, shared_workflows};

use super::identity;
use anyhow::Result;
use records::{free_name, make_room, take_over};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event, now_ms_i64 as now_ms,
    rpc::coordinator::WorkerPlace,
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
pub(super) struct Saved {
    #[serde(default)]
    pub(super) projects: Vec<ProjectRecord>,
    /// Coordinated: this worker's name, as the coordinator last said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) me: String,
    /// Coordinated: the other workers' places, as last synced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) places: Vec<WorkerPlace>,
    /// Coordinated: each project's declared agents' bindings, as the
    /// coordinator holds them (`reconcile.rs` hands them over).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub(super) bindings: serde_json::Map<String, serde_json::Value>,
    /// Coordinated: the workflows each project's file applies, by id, as
    /// the worker that runs it sent them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) workflows: BTreeMap<String, Vec<String>>,
    /// Coordinated: the workers on hosts another one made, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) made: Vec<String>,
    /// Coordinated: the workers that are runs, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) runs: Vec<String>,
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
    let located = match observe_in(&vendetta_protocol_rt::state_directory(), cwd, now_ms()) {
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
    if vendetta_protocol_rt::in_chats(cwd) {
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
    if let Some(place) = vendetta_base::project_identity::sandbox_of(id) {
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
            leave_room(&mut record.checkouts);
            record.checkouts.push(Checkout {
                worker: String::new(),
                place: HOST.into(),
                path: top.into(),
                seen_ms: now,
                state: CheckoutState::Present,
                worktree,
            });
            changed = true;
        }
    }
    (changed || stale, changed)
}

/// Drops one of this host's checkouts where it has the most kept: a gone one,
/// else a linked worktree, else another clone, of each the one seen longest
/// ago. The rest keep the order they were filed in, and the first clone there
/// stays: starts take it.
fn leave_room(checkouts: &mut Vec<Checkout>) {
    let here = || checkouts.iter().enumerate().filter(|(_, c)| c.own_host());
    if here().count() < MAX_CHECKOUTS {
        return;
    }
    let there = |c: &Checkout| c.state == CheckoutState::Present;
    let first = here().find(|(_, c)| there(c) && !c.worktree);
    let first = first.map(|(index, _)| index);
    let dropped = here()
        .filter(|(index, _)| Some(*index) != first)
        .min_by_key(|(_, c)| (there(c), !c.worktree, c.seen_ms))
        .map(|(index, _)| index);
    if let Some(index) = dropped {
        checkouts.remove(index);
    }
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
        let read = read(&vendetta_protocol_rt::state_directory())
            .map(|saved| {
                (saved.projects.iter())
                    .map(|record| (record.id.clone(), record.name.clone()))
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

pub fn chats_record() -> ProjectRecord {
    ProjectRecord {
        id: CHATS_ID.into(),
        name: vendetta_protocol::CHATS.into(),
        default_place: HOST.into(),
        chats: true,
        ..ProjectRecord::default()
    }
}

fn update_in(dir: &Path, change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    vendetta_protocol_rt::private_state_directory(dir)?;
    let lock = vendetta_protocol_rt::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let mut saved = Arc::unwrap_or_clone(read(dir)?);
    if change(&mut saved) {
        let temporary = format!("{}.projects.tmp", vendetta_protocol_rt::process::uuid()?);
        vendetta_protocol_rt::write_state(dir, FILE, &temporary, &serde_json::to_vec(&saved)?)?;
    }
    Ok(saved)
}

/// The saved projects, parsed again only when the file changes: listings
/// locate every cwd they show here.
fn read(dir: &Path) -> Result<Arc<Saved>> {
    vendetta_instance::instance_local! {
        static SAVED: vendetta_protocol_rt::StateCache<Saved> = vendetta_protocol_rt::StateCache::new();
    }
    SAVED.shared(
        dir,
        FILE,
        MAX_BYTES,
        "The saved projects exceed their size limit",
        "Invalid saved projects",
    )
}
