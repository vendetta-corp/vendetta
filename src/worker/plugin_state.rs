//! A run-once plugin goes on where it stood on another computer
//! (docs/coordinator.md, "Leases"): its state files, which the plugin saves
//! as it always did, are mirrored to the coordinator under its lease
//! (`coordinator::plugin_state`) and put in place on the next holder before
//! the plugin starts there. A worker with no coordinator does none of this.

use super::credentials::Under;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_coordinator::coordinator::plugin_state::{
    Content, FOLDERS, Kept, MAX_FILE, MAX_JOB, credential, folder, job_of, may_hold, secret,
};
use vendetta_protocol::{moving, rpc::coordinator::LEASE_STALE};

/// The most the last put after a plugin exited takes.
const LAST: Duration = Duration::from_secs(10);
const CALL: Duration = Duration::from_secs(15);
/// A file over this is put no more often than every [`spaced`].
const BIG: usize = 64 * 1024;
const CURSORS: &str = ".cursors";

/// How often the files are looked at.
fn tick() -> Duration {
    vendetta_protocol::timer("PLUGIN_STATE", Duration::from_secs(1))
}

fn spaced() -> Duration {
    tick() * 5
}

type Stamps = BTreeMap<String, (u64, u64, i64, i64)>;

/// What the coordinator has of one job's files.
#[derive(Default)]
struct Sent {
    /// Each file's hash as it was sent.
    files: BTreeMap<String, [u8; 32]>,
    /// The local files when last looked at.
    stamps: Stamps,
    big: Option<Instant>,
    retry: Option<Instant>,
}

#[derive(Default)]
struct Job {
    /// When its supervisor last asked for it.
    asked: Option<Instant>,
    /// The worker id and epoch the local files were made ready for.
    ready: Option<(String, u64)>,
    running: usize,
    /// The last put after an exit has not gone through: the leases still
    /// count that plugin, so the grant is not given up.
    owed: bool,
    /// A put was refused `lease_stale`: none follows at that epoch.
    lost: bool,
    said: BTreeSet<String>,
    sent: Arc<Mutex<Sent>>,
}

#[derive(Default)]
struct State {
    jobs: BTreeMap<String, Job>,
    thread: bool,
}

vendetta_instance::instance_local! {
    /// Which link this is: what is offered on one ends with it.
    static LINK: AtomicU64 = AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    static STATE: Mutex<Option<State>> = Mutex::new(None);
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut state = STATE.lock().unwrap();
    f(state.get_or_insert_with(State::default))
}

fn held(job: &str) -> Option<(String, u64)> {
    let held = super::leases::held().into_iter().find(|l| l.job == job)?;
    Some((held.holder, held.epoch))
}

/// The supervisors' lease gate: a plugin that keeps state starts only once
/// its files are those of the job's grant.
pub fn gate(job: &str) -> bool {
    // Not asked for, so never held with the plugin kept from starting.
    if secret(job).is_some() && super::plugin_keys::unheld(job) {
        return false;
    }
    let leased = super::leases::gate(job);
    if folder(job).is_none() {
        return leased;
    }
    let held = held(job);
    if leased && held.is_none() {
        // A worker alone.
        return true;
    }
    if vendetta_base::enrollment::worker_id().is_none() {
        return leased;
    }
    with(|state| {
        let entry = state.jobs.entry(job.to_owned()).or_default();
        entry.asked = Some(Instant::now());
        let ready = held.is_some() && entry.ready == held;
        watch(state);
        leased && ready
    })
}

fn watch(state: &mut State) {
    if !state.thread {
        state.thread = vendetta_instance::Builder::new()
            .name("plugin state".into())
            .spawn(run)
            .is_ok();
    }
}

/// The supervisors' word that a leased plugin started or has exited. After
/// an exit its files are put a last time, and until they went out the leases
/// are not told, so the job is not given up.
pub fn running(job: &str, started: bool) {
    if folder(job).is_none() {
        return super::leases::plugin_running(job, started);
    }
    if started {
        let counted = with(|state| {
            let entry = state.jobs.entry(job.to_owned()).or_default();
            entry.running += 1;
            // Started again before its last put went out: the leases count
            // the earlier one still, which is this one now.
            std::mem::take(&mut entry.owed)
        });
        if !counted {
            super::leases::plugin_running(job, true);
        }
        return;
    }
    let last = with(|state| {
        let entry = state.jobs.entry(job.to_owned()).or_default();
        entry.running = entry.running.saturating_sub(1);
        let ready = entry.ready.clone().filter(|_| entry.running == 0);
        let (me, epoch) = ready.filter(|_| !entry.lost)?;
        entry.owed = true;
        let sent = entry.sent.clone();
        watch(state);
        Some((me, epoch, sent))
    });
    let Some((me, epoch, sent)) = last else {
        return super::leases::plugin_running(job, false);
    };
    let until = Instant::now() + LAST;
    if put(job, &me, epoch, &sent, Some(until), true) {
        settle(job);
    }
}

/// The last put went out or never will: the leases hear of the exit.
fn settle(job: &str) {
    let owed = with(|state| {
        let entry = state.jobs.entry(job.to_owned()).or_default();
        std::mem::take(&mut entry.owed)
    });
    if owed {
        super::leases::plugin_running(job, false);
    }
}

/// A new link: the coordinator may wait for files this worker has, of jobs
/// its plugins here may not even run. Each is offered once, without a lease.
pub fn linked() {
    let link = LINK.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = vendetta_instance::Builder::new()
        .name("plugin state offer".into())
        .spawn(move || offer(link));
}

pub fn unlinked() {
    LINK.fetch_add(1, Ordering::AcqRel);
}

fn offer(link: u64) {
    let Some(me) = vendetta_base::enrollment::worker_id() else {
        return;
    };
    let mut jobs = BTreeSet::new();
    for name in FOLDERS {
        let directory = vendetta_protocol_rt::state_directory().join(name);
        let entries = std::fs::read_dir(directory).into_iter().flatten();
        for entry in entries.flatten() {
            jobs.extend((entry.file_name().to_str()).and_then(|file| job_of(name, file)));
        }
    }
    let markers = markers();
    jobs.retain(|job| markers.get(job).is_none_or(|mine| mine.worker != me));
    while !jobs.is_empty() && LINK.load(Ordering::Acquire) == link {
        jobs.retain(
            |job| match send(job, &me, 0, &mut Sent::default(), true, CALL) {
                Ok(()) => false,
                Err(error) => {
                    let why = format!("{error:#}");
                    // Not waited for.
                    let refused = why.starts_with(LEASE_STALE);
                    if !refused {
                        say(job, &why);
                    }
                    !refused
                }
            },
        );
        if !jobs.is_empty() {
            std::thread::sleep(spaced());
        }
    }
}

fn run() {
    loop {
        let jobs: Vec<String> = with(|state| {
            let jobs: Vec<String> = state
                .jobs
                .iter()
                .filter(|(_, job)| {
                    job.running > 0 || job.owed || job.asked.is_some_and(|at| at.elapsed() < LAST)
                })
                .map(|(name, _)| name.clone())
                .collect();
            state.thread = !jobs.is_empty();
            jobs
        });
        if jobs.is_empty() {
            return;
        }
        for job in jobs {
            look(&job);
        }
        std::thread::sleep(tick());
    }
}

fn look(job: &str) {
    let held = held(job);
    let (ready, lost, running, owed, sent) = with(|state| {
        let entry = state.jobs.entry(job.to_owned()).or_default();
        let (ready, sent) = (entry.ready.clone(), entry.sent.clone());
        (ready, entry.lost, entry.running, entry.owed, sent)
    });
    // By what it was ready for: a job handed over is held no more, yet still
    // granted until released.
    if owed && let Some((me, epoch)) = &ready {
        // No longer of that coordinator, there is no one to put to.
        if vendetta_base::enrollment::worker_id().as_ref() != Some(me)
            || put(job, me, *epoch, &sent, None, true)
        {
            settle(job);
        }
        return;
    }
    match held {
        Some((me, epoch)) if ready == Some((me.clone(), epoch)) => {
            if lost {
            } else if awaits(job) {
                ask_again(job, &me, epoch, &sent);
            } else {
                put(job, &me, epoch, &sent, None, false);
            }
        }
        // An earlier process of it still writes.
        Some(_) if running > 0 => {}
        Some((me, epoch)) => match sync(job, &me, epoch, &sent) {
            Ok(()) => with(|state| {
                let entry = state.jobs.entry(job.to_owned()).or_default();
                entry.ready = Some((me, epoch));
                entry.lost = false;
                entry.said.clear();
            }),
            Err(error) => say(job, &format!("{error:#}")),
        },
        None => {}
    }
}

/// Whether the holder has no secret file and has seen no record: a computer
/// that has the file may still hand it in.
fn awaits(job: &str) -> bool {
    secret(job).is_some()
        && !markers().contains_key(job)
        && stamps(job).is_ok_and(|stamps| stamps.is_empty())
}

fn ask_again(job: &str, me: &str, epoch: u64, sent: &Mutex<Sent>) {
    let waits = sent.lock().unwrap().retry;
    if waits.is_some_and(|at| Instant::now() < at) {
        return;
    }
    if let Err(error) = sync(job, me, epoch, sent) {
        say(job, &format!("{error:#}"));
    }
    sent.lock().unwrap().retry = Some(Instant::now() + spaced());
}

/// Logs why `job`'s state is not in step, once for each reason.
fn say(job: &str, why: &str) {
    let news = with(|state| {
        let entry = state.jobs.entry(job.to_owned()).or_default();
        entry.said.insert(why.to_owned())
    });
    if news {
        eprintln!("Plugin state of {job}: {why}");
    }
}

/// Makes the local files those of the grant at `epoch`: the record's replace
/// them unless they are as new, and what is here then is put.
fn sync(job: &str, me: &str, epoch: u64, sent: &Mutex<Sent>) -> Result<()> {
    let answer = call(
        "plugin_state_get",
        json!({"job": job, "epoch": epoch}),
        CALL,
    )?;
    let record = answer.get("record").context("No record in the answer")?;
    let record: Option<Kept> = serde_json::from_value(record.clone())?;
    let marker = markers().get(job).cloned();
    let newer = |record: &Kept| {
        !marker
            .as_ref()
            .is_some_and(|mine| mine.worker == me && record.epoch <= mine.epoch)
    };
    // A file whose credential the owner had forgotten: what is here stays.
    let mut forgotten = Vec::new();
    if let Some(record) = record.as_ref().filter(|record| newer(record)) {
        forgotten = replace(job, me, record)?;
    }
    let mut sent = sent.lock().unwrap();
    *sent = Sent::default();
    // Whatever the record has that is not here is removed from it.
    let kept = record.iter().flat_map(|record| record.files.keys());
    sent.files = kept
        .filter(|name| !forgotten.contains(name))
        .map(|name| (name.clone(), [0; 32]))
        .collect();
    send(job, me, epoch, &mut sent, true, CALL)?;
    // With no record of a secret there is nothing the local files are of.
    if secret(job).is_some() && record.is_none() && sent.files.is_empty() {
        return Ok(());
    }
    mark(job, me, epoch)
}

/// The local files of `job` are those of the grant at `epoch`.
fn mark(job: &str, me: &str, epoch: u64) -> Result<()> {
    let mut markers = markers();
    if markers
        .get(job)
        .is_some_and(|mine| mine.worker == me && mine.epoch == epoch)
    {
        return Ok(());
    }
    let worker = me.to_owned();
    markers.insert(job.to_owned(), Marker { worker, epoch });
    vendetta_protocol_rt::write_private(&marker_file(), &serde_json::to_vec(&markers)?)
}

/// Puts what changed; `until` for the last put, which waits for one on its
/// way and for nothing else. `whole` puts at once. Whether nothing is left to
/// do at this grant: it went through, or the grant is another's.
fn put(
    job: &str,
    me: &str,
    epoch: u64,
    sent: &Mutex<Sent>,
    until: Option<Instant>,
    whole: bool,
) -> bool {
    let mut sent = loop {
        match sent.try_lock() {
            Ok(sent) => break sent,
            Err(TryLockError::Poisoned(sent)) => break sent.into_inner(),
            Err(TryLockError::WouldBlock) => {
                if until.is_none_or(|until| Instant::now() >= until) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    if until.is_none() && sent.retry.is_some_and(|at| Instant::now() < at) {
        return false;
    }
    let time = until.map_or(CALL, |until| {
        until.saturating_duration_since(Instant::now())
    });
    let Err(error) = send(job, me, epoch, &mut sent, whole, time) else {
        return true;
    };
    sent.retry = Some(Instant::now() + spaced());
    drop(sent);
    let why = format!("{error:#}");
    let stale = why.starts_with(LEASE_STALE);
    if stale {
        with(|state| {
            let entry = state.jobs.entry(job.to_owned()).or_default();
            // A grant made ready since is not the one refused.
            if entry.ready.as_ref().is_some_and(|ready| ready.1 == epoch) {
                entry.lost = true;
            }
        });
    }
    say(job, &why);
    stale
}

/// One `plugin_state_put` of the files that differ from what `sent` says.
/// `whole` sends at once, even when nothing differs.
fn send(
    job: &str,
    me: &str,
    epoch: u64,
    sent: &mut Sent,
    whole: bool,
    time: Duration,
) -> Result<()> {
    let stamps = stamps(job)?;
    if !whole && stamps == sent.stamps {
        return Ok(());
    }
    let mut hashes = sent.files.clone();
    let mut files = BTreeMap::new();
    let mut big = false;
    let outgoing = outgoing(job, me, &stamps);
    for (name, raw) in &outgoing {
        let hash: [u8; 32] = Sha256::digest(raw).into();
        let secret = secret(job) == Some(name.as_str());
        let changed = hashes.insert(name.clone(), hash) != Some(hash);
        // A credential the owner forgot goes in again with the last put, or a
        // move would bring back an older file of the next computer.
        if changed || whole && secret && !super::credentials::recorded(&credential(job))? {
            big |= raw.len() > BIG;
            let content = if secret {
                // The credential first, then the record that names it.
                let name = credential(job);
                let under = match epoch {
                    0 => Under::Nothing,
                    epoch => Under::Epoch(epoch),
                };
                let version = super::credentials::sync(&name, raw, under)?.version;
                Content::Credential { name, version }
            } else {
                Content::pack(raw)?
            };
            files.insert(name.clone(), Some(content));
        }
    }
    // Only what is gone here: one left out above stays as it was sent.
    for name in sent.files.keys() {
        if !stamps.contains_key(name) {
            hashes.remove(name);
            files.insert(name.clone(), None);
        }
    }
    if big && !whole && sent.big.is_some_and(|at| at.elapsed() < spaced()) {
        return Ok(());
    }
    // A computer without the secret file makes no record of it.
    let nothing = secret(job).is_some() && files.is_empty() && sent.files.is_empty();
    if !nothing && (whole || !files.is_empty()) {
        let removed = secret(job).is_some_and(|name| files.get(name) == Some(&None));
        let params = json!({"job": job, "epoch": epoch, "files": files});
        call("plugin_state_put", params, time)?;
        // From here on the record is not newer than what is here.
        if epoch > 0 && secret(job).is_some() {
            mark(job, me, epoch)?;
        }
        if removed {
            super::credentials::discard(&credential(job))?;
        }
    }
    sent.files = hashes;
    sent.stamps = stamps;
    sent.retry = None;
    if big {
        sent.big = Some(Instant::now());
    }
    Ok(())
}

/// `job`'s files as they leave this computer. A cursors file of another write
/// of its state file is left out, as is a file that cannot be read or that
/// the coordinator would refuse for its size.
fn outgoing(job: &str, me: &str, stamps: &Stamps) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut states: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let directory = directory(job);
    let mut total = 0;
    // A state file sorts before its cursors file.
    for name in stamps.keys() {
        let Ok(raw) = std::fs::read(directory.join(name)) else {
            continue;
        };
        if secret(job) == Some(name.as_str()) {
            files.insert(name.clone(), raw);
            continue;
        }
        let left = match name.strip_suffix(CURSORS) {
            Some(state) => match states.get(state) {
                Some(state) => moving::leaving_cursors(me, state, &raw),
                None => Ok(None),
            },
            None => moving::leaving(me, &raw).map(Some),
        };
        match left {
            Ok(Some(left)) if !fits(&left, total) => {
                say(job, &format!("{name} is too large to go along"));
            }
            Ok(Some(left)) => {
                total += left.len() as u64;
                files.insert(name.clone(), left);
                states.insert(name.clone(), raw);
            }
            Ok(None) => {}
            Err(error) => say(job, &format!("{name}: {error:#}")),
        }
    }
    files
}

/// Whether the coordinator takes a file of `raw` beside `total` bytes of others.
fn fits(raw: &[u8], total: u64) -> bool {
    let len = raw.len() as u64;
    len <= MAX_FILE && total + len <= MAX_JOB
}

/// Replaces `job`'s local files with `record`'s; gives those whose
/// credential there is no more.
fn replace(job: &str, me: &str, record: &Kept) -> Result<Vec<String>> {
    let mut arrived = Vec::new();
    let mut forgotten = Vec::new();
    for (name, content) in &record.files {
        if !may_hold(job, name) {
            continue;
        }
        match content {
            Content::Gz(_) => arrived.push((name, moving::arriving(me, &content.unpack()?)?)),
            Content::Credential { name: kept, .. } => match super::credentials::arrive(kept)? {
                Some(value) => arrived.push((name, value)),
                None => forgotten.push(name.clone()),
            },
        }
    }
    let directory = directory(job);
    vendetta_protocol_rt::private_state_directory(&directory)?;
    let local = stamps(job)?;
    // No old cursors beside a new state file.
    for name in local.keys().filter(|name| name.ends_with(CURSORS)) {
        std::fs::remove_file(directory.join(name))?;
    }
    for (name, raw) in &arrived {
        vendetta_protocol_rt::write_private(&directory.join(name), raw)?;
    }
    for name in local.keys().filter(|name| !name.ends_with(CURSORS)) {
        // One that cannot be read, or is too large, was never sent: it stays.
        if record.files.contains_key(name) {
            continue;
        }
        if secret(job) == Some(name.as_str()) {
            std::fs::remove_file(directory.join(name))?;
            super::credentials::discard(&credential(job))?;
        } else if std::fs::read(directory.join(name))
            .is_ok_and(|raw| moving::leaving(me, &raw).is_ok_and(|left| fits(&left, 0)))
        {
            std::fs::remove_file(directory.join(name))?;
        }
    }
    Ok(forgotten)
}

fn directory(job: &str) -> PathBuf {
    vendetta_protocol_rt::state_directory().join(folder(job).unwrap_or_default())
}

/// `job`'s files here, each with what tells that it changed.
fn stamps(job: &str) -> Result<Stamps> {
    let mut stamps = Stamps::new();
    let entries = match std::fs::read_dir(directory(job)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(stamps),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !may_hold(job, &name) {
            continue;
        }
        // Gone since it was listed: the next look says so.
        if let Ok(meta) = std::fs::symlink_metadata(entry.path())
            && meta.is_file()
        {
            let stamp = (meta.len(), meta.ino(), meta.mtime(), meta.mtime_nsec());
            stamps.insert(name, stamp);
        }
    }
    Ok(stamps)
}

/// Which grant the local files of a job are of.
#[derive(Clone, Serialize, Deserialize)]
struct Marker {
    worker: String,
    epoch: u64,
}

fn marker_file() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("plugin-state.json")
}

fn markers() -> BTreeMap<String, Marker> {
    let path: &Path = &marker_file();
    vendetta_protocol_rt::load_json(path, 1024 * 1024).unwrap_or_else(|error| {
        eprintln!("Plugin state: {error:#}");
        BTreeMap::new()
    })
}

fn call(method: &str, params: Value, time: Duration) -> Result<Value> {
    super::coordinator::call(method, params, time)
}
