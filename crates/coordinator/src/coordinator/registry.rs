//! The enrolled workers: `workers.json` in the coordinator's state, private,
//! with each worker's public keys and its token's digest only, and which of
//! them are linked now.

use super::{
    digest, now_ms,
    who_runs::{Computer, Linked},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_base::{
    placement::Place,
    settings::placement::{Kind, Os},
};
use vendetta_protocol::{
    BuildInfo, Event,
    rpc::coordinator::{
        LEASES_PROTOCOL, LINK_PROTOCOL, LINK_PROTOCOL_MIN, LinkHello, MasterStart, RolloutLeftOut,
        WORKERS_PROTOCOL, Worker, WorkerState, valid_worker_id,
    },
};
use vendetta_protocol_rt::{boot_now, write_private};

/// The most workers one coordinator enrolls.
pub(crate) const MAX_WORKERS: usize = 64;

/// Whether a worker that last linked with `revision` and `build` runs other code
/// than `mine`: their commits when both name one, as a build (the executable's
/// hash) differs on every platform; their builds otherwise. A worker that never
/// linked (no build) is not.
fn outdated(revision: Option<&str>, build: &str, mine: &BuildInfo) -> bool {
    fn named(revision: Option<&str>) -> Option<&str> {
        revision.filter(|revision| !revision.is_empty())
    }
    match (named(revision), named(mine.revision.as_deref())) {
        (Some(theirs), Some(mine)) => theirs != mine,
        _ => !build.is_empty() && build != mine.build,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub identity_pub: String,
    pub seal_pub: String,
    pub token_sha256: String,
    pub enrolled_ms: i64,
    #[serde(default)]
    pub last_seen_ms: i64,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub build: String,
    /// Its app's endpoint, as its last link said; none for a host another
    /// worker made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// The owner's pick of its icon; none, its OS's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The harness its Master starts on, as its last link said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_harness: Option<String>,
    /// What that harness starts with there, as its last link said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_logins: Option<vendetta_protocol::rpc::coordinator::MasterLogins>,
    /// The worker that made this one's host (`coordinator_invite_for`): it
    /// is never sealed a synced credential nor granted a lease.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisioned_by: Option<String>,
    /// Its kind, when its host is a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<vendetta_protocol::rpc::hosts::RunKind>,
}

impl Record {
    /// Whether it runs on a host another worker made.
    pub(super) fn made(&self) -> bool {
        self.provisioned_by.is_some()
    }

    /// Refuses a made host's that says more of itself than one has to: every
    /// record is in one file, and in what each worker lists. Its run's kind is
    /// the word of the worker that made it.
    fn short(&self) -> Result<()> {
        let said = Self {
            run: None,
            ..self.clone()
        };
        ensure!(
            !self.made() || serde_json::to_vec(&said)?.len() <= MADE_RECORD,
            "{}: the worker says too much of itself",
            vendetta_protocol::rpc::hosts::PROVISIONED_HOST
        );
        Ok(())
    }
}

/// The most bytes of a made host's record.
const MADE_RECORD: usize = 8 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    workers: Vec<Record>,
    #[serde(default)]
    former: Vec<Former>,
}

/// A worker that left or was removed, by its identity key: joining again,
/// it is the same worker, with its id and name, so the apps' chats of its
/// agents stay theirs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Former {
    pub identity_pub: String,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The owner removed it: its chats go from every app. One that left keeps
    /// them, as it may join again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// A worker's app address, as last checked from here.
struct Address {
    url: String,
    answers: bool,
    /// Checks in a row it did not answer, and when the last of them counted.
    misses: u32,
    missed: Option<Instant>,
}

/// An app address that answered is offered until it misses this many checks in a row.
const ADDRESS_MISSES: u32 = 3;
/// Misses closer together than this count as one: each new link checks again.
const MISS_SPACING: Duration = Duration::from_secs(60);

/// Former workers kept at most.
const MAX_FORMER: usize = 256;

/// The links of a coordinator that stops end this close together at most.
const STOPPED_WITHIN_MS: i64 = 5_000;

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

pub struct Registry {
    path: PathBuf,
    records: Mutex<Vec<Record>>,
    former: Mutex<Vec<Former>>,
    /// Linked workers: the link session that holds each.
    live: Mutex<HashMap<String, u64>>,
    next_session: AtomicU64,
    /// The link protocol each worker last linked with, since this coordinator started.
    spoken: Mutex<HashMap<String, u32>>,
    /// When each worker's last link ended, since this coordinator started.
    gone: Mutex<HashMap<String, (i64, Duration)>>,
    /// When each linked worker's link began, by [`boot_now`].
    linked_at: Mutex<HashMap<String, Duration>>,
    /// What checking each linked worker's app address found, since this
    /// coordinator started.
    addresses: Mutex<HashMap<String, Address>>,
    opened_ms: i64,
    opened: Duration,
    /// The workers linked as the last coordinator stopped that did not link since, and
    /// until when they are awaited.
    awaited: Mutex<(HashSet<String>, Instant)>,
    build: BuildInfo,
    /// `[coordinator] agents`, as last read.
    agents_here: AtomicBool,
    publish: Publish,
    /// Counts changes: each link tells its worker once it moved.
    version: AtomicU64,
}

/// Whether `record` holds `name`. Files are kept under a worker's name, and a
/// Mac's disk takes `Mac` and `mac` for one.
fn same_name(record: &Record, name: &str) -> bool {
    record.name.to_lowercase() == name.to_lowercase()
}

impl Registry {
    pub fn open(path: PathBuf, build: BuildInfo, publish: Publish) -> Result<Self> {
        let mut file = vendetta_protocol_rt::load_json::<File>(&path, super::MAX_STATE)?;
        for made in file.workers.iter_mut().filter(|record| record.made()) {
            made.app_url = None;
        }
        let stopped = file.workers.iter().map(|record| record.last_seen_ms).max();
        let linked = |record: &&Record| {
            record.last_seen_ms > 0
                && stopped.is_some_and(|at| at - record.last_seen_ms <= STOPPED_WITHIN_MS)
        };
        let awaited = file.workers.iter().filter(linked);
        let awaited = awaited.map(|record| record.id.clone()).collect();
        let until = Instant::now()
            + vendetta_protocol::deadline("WORKERS_BACK", vendetta_link::BACKOFF_MOST);
        Ok(Self {
            path,
            records: Mutex::new(file.workers),
            former: Mutex::new(file.former),
            live: Mutex::default(),
            next_session: AtomicU64::new(1),
            spoken: Mutex::default(),
            gone: Mutex::default(),
            linked_at: Mutex::default(),
            addresses: Mutex::default(),
            opened_ms: now_ms(),
            opened: boot_now(),
            awaited: Mutex::new((awaited, until)),
            build,
            agents_here: AtomicBool::new(false),
            publish,
            version: AtomicU64::new(0),
        })
    }

    fn save(&self, records: &[Record]) -> Result<()> {
        let file = File {
            workers: records.to_vec(),
            former: self.former.lock().unwrap().clone(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }

    /// The coordinator stops: the workers linked now are seen now, so the next
    /// one awaits them.
    pub(super) fn stopping(&self) {
        let live = self.live.lock().unwrap().clone();
        let mut records = self.records.lock().unwrap();
        for record in &mut *records {
            if live.contains_key(&record.id) {
                record.last_seen_ms = now_ms();
            }
        }
        if let Err(error) = self.save(&records) {
            eprintln!("Coordinator: saving the registry: {error:#}");
        }
    }

    /// Tells `list_workers` subscribers: something they show changed.
    pub fn changed(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
        (self.publish)(&Event::Workers);
    }

    /// Moves with every change `list_workers` shows.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn build(&self) -> &BuildInfo {
        &self.build
    }

    /// Each enrolled worker's id, name, and public sealing key (base64): a
    /// provisioned one's never, since nothing synced is sealed to it.
    pub(crate) fn seal_keys(&self) -> Vec<(String, String, String)> {
        self.records
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.provisioned_by.is_none())
            .map(|record| {
                (
                    record.id.clone(),
                    record.name.clone(),
                    record.seal_pub.clone(),
                )
            })
            .collect()
    }

    /// The keys the coordinator's own release may be signed with: the owner's
    /// own workers', never a host's that another worker made.
    pub(super) fn release_keys(&self) -> Vec<String> {
        self.records
            .lock()
            .unwrap()
            .iter()
            .filter(|record| !record.made())
            .map(|record| record.identity_pub.clone())
            .collect()
    }

    /// Each linked worker's app address, for [`Self::address_checked`].
    pub(super) fn app_addresses(&self) -> Vec<(String, String)> {
        let live = self.live.lock().unwrap().clone();
        let records = self.records.lock().unwrap();
        (records.iter())
            .filter(|record| live.contains_key(&record.id))
            .filter_map(|record| Some((record.id.clone(), record.app_url.clone()?)))
            .collect()
    }

    /// Worker `id`'s app address `url` answered at `now`, or nothing serves
    /// there. Such a one is listed no more, until it answers.
    pub(super) fn address_checked(&self, id: &str, url: &str, answered: bool, now: Instant) {
        let mut addresses = self.addresses.lock().unwrap();
        let known = addresses.get(id).filter(|known| known.url == url);
        let was = known.map(|known| known.answers);
        let (mut misses, mut missed) =
            known.map_or((0, None), |known| (known.misses, known.missed));
        if answered {
            (misses, missed) = (0, None);
        } else if missed.is_none_or(|at| now.saturating_duration_since(at) >= MISS_SPACING) {
            (misses, missed) = (misses.saturating_add(1), Some(now));
        }
        let answers = answered || (was == Some(true) && misses < ADDRESS_MISSES);
        addresses.insert(
            id.to_owned(),
            Address {
                url: url.to_owned(),
                answers,
                misses,
                missed,
            },
        );
        drop(addresses);
        if answers == was.unwrap_or(true) {
            return;
        }
        let name = self.name(id).unwrap_or_default();
        eprintln!(
            "Coordinator: {name}'s app address {}",
            if answers {
                "answers again: apps are offered it"
            } else {
                "serves nothing: apps are not offered it"
            }
        );
        self.changed();
    }

    pub fn list(&self) -> Vec<Worker> {
        let live = self.live.lock().unwrap().clone();
        let spoken = self.spoken.lock().unwrap().clone();
        let awaited = self.awaited();
        let silent: HashMap<String, String> = (self.addresses.lock().unwrap().iter())
            .filter(|(_, address)| !address.answers)
            .map(|(id, address)| (id.clone(), address.url.clone()))
            .collect();
        let without_agents = self.without_agents();
        let mut workers: Vec<Worker> = self
            .records
            .lock()
            .unwrap()
            .iter()
            .map(|record| Worker {
                id: record.id.clone(),
                name: record.name.clone(),
                os: record.os.clone(),
                arch: record.arch.clone(),
                tags: record.tags.clone(),
                state: match spoken.get(&record.id) {
                    _ if !live.contains_key(&record.id) => WorkerState::Unreachable,
                    Some(protocol) if *protocol < WORKERS_PROTOCOL => WorkerState::NeedsUpdate,
                    _ => WorkerState::Linked,
                },
                awaited: awaited.contains(&record.id),
                last_seen_ms: record.last_seen_ms,
                build: BuildInfo {
                    version: record.version.clone(),
                    revision: record.revision.clone(),
                    build: record.build.clone(),
                },
                outdated: outdated(record.revision.as_deref(), &record.build, &self.build),
                app_url: (record.app_url.clone()).filter(|url| silent.get(&record.id) != Some(url)),
                icon: record.icon.clone(),
                run: record.run.clone(),
                no_agents: without_agents.as_ref() == Some(&record.id),
                sandboxes: Vec::new(),
                leases: Vec::new(),
            })
            .collect();
        workers.sort_by(|a, b| a.name.cmp(&b.name));
        workers
    }

    /// The workers linked as the last coordinator stopped that may be about to link.
    /// The workers the coordinator still waits on after a restart.
    pub(super) fn awaited(&self) -> HashSet<String> {
        let awaited = self.awaited.lock().unwrap();
        if Instant::now() < awaited.1 {
            awaited.0.clone()
        } else {
            HashSet::new()
        }
    }

    /// Whether worker `id` runs on the coordinator's own computer.
    pub(super) fn is_coordinator_host(&self, id: &str) -> bool {
        super::local_worker(self).as_deref() == Some(id)
    }

    /// Whether agents may start on the coordinator's own computer.
    pub(super) fn agents_here(&self) -> bool {
        self.agents_here.load(Ordering::Acquire)
    }

    /// `[coordinator] agents` is now `allowed`.
    pub(super) fn let_agents_here(&self, allowed: bool) {
        if self.agents_here.swap(allowed, Ordering::AcqRel) != allowed {
            self.changed();
        }
    }

    /// The id of the worker no agent may start on: the one on the coordinator's own computer,
    /// while `[coordinator] agents` is off.
    pub fn without_agents(&self) -> Option<String> {
        if self.agents_here() {
            return None;
        }
        super::local_worker(self)
    }

    /// Whether worker `id` is about to be reached: it is awaited, or said hello.
    pub(super) fn comes(&self, id: &str) -> bool {
        self.awaited().contains(id) || self.linked(id)
    }

    /// Whether an active (enrolled) worker has `id` and `token_sha256`.
    pub fn has_active_token(&self, id: &str, token_sha256: &str) -> bool {
        self.records
            .lock()
            .unwrap()
            .iter()
            .any(|record| record.id == id && record.token_sha256 == token_sha256)
    }

    /// Every worker as a grant is decided: `master` is the id of the Master's, as `master.rs`
    /// alone resolves it.
    pub(super) fn computers(&self, master: Option<&str>) -> Vec<Computer> {
        let live = self.live.lock().unwrap().clone();
        let spoken = self.spoken.lock().unwrap().clone();
        let gone = self.gone.lock().unwrap().clone();
        let linked_at = self.linked_at.lock().unwrap().clone();
        (self.records.lock().unwrap().iter())
            .map(|record| Computer {
                id: record.id.clone(),
                place: Place {
                    name: record.name.clone(),
                    worker: record.name.clone(),
                    os: Os::parse(&record.os).unwrap_or(Os::Linux),
                    tags: record.tags.clone(),
                    kind: Kind::Host,
                },
                made: record.made(),
                old: (spoken.get(&record.id)).is_some_and(|spoken| *spoken < LEASES_PROTOCOL),
                master: master == Some(record.id.as_str()),
                enrolled_ms: record.enrolled_ms,
                link: match linked_at.get(&record.id) {
                    Some(since) if live.contains_key(&record.id) => Linked::Since(*since),
                    _ => Linked::Gone(gone.get(&record.id).map_or(self.opened, |gone| gone.1)),
                },
            })
            .collect()
    }

    /// Records a worker; `token` is kept as its digest only. A worker whose
    /// identity key the coordinator knows, enrolled still or formerly, is
    /// the same worker: it keeps its id and name, and the new token replaces
    /// the old. A key is public and a join proves none, so a made host's code
    /// takes no other worker's: only that host's own again. Returns the
    /// worker's id.
    pub fn enroll(&self, record: Record, token: &str) -> Result<String> {
        self.enroll_as(None, record, token)
    }

    /// `enroll`, for `again`, a worker whose join's answer may have been
    /// lost: only while it is enrolled and has not linked.
    pub(super) fn enroll_as(
        &self,
        again: Option<&str>,
        mut record: Record,
        token: &str,
    ) -> Result<String> {
        let mut records = self.records.lock().unwrap();
        let known = records
            .iter()
            .position(|known| known.identity_pub == record.identity_pub);
        let awaited = |id: &str| {
            known.is_some_and(|known| records[known].id == id && records[known].last_seen_ms == 0)
        };
        ensure!(again.is_none_or(awaited), super::enroll::USED);
        let former = self
            .former
            .lock()
            .unwrap()
            .iter()
            .find(|former| former.identity_pub == record.identity_pub)
            .cloned();
        let its_own = |known: usize| {
            let known = &records[known];
            known.provisioned_by == record.provisioned_by && known.name == record.name
        };
        ensure!(
            !record.made() || (former.is_none() && known.is_none_or(its_own)),
            "{}: the identity key is another worker's",
            vendetta_protocol::rpc::hosts::PROVISIONED_HOST
        );
        if let Some(index) = known {
            let known = &records[index];
            (record.id, record.name, record.enrolled_ms, record.icon) = (
                known.id.clone(),
                known.name.clone(),
                known.enrolled_ms,
                known.icon.clone(),
            );
        } else if let Some(former) = former {
            record.id = former.id;
            record.icon = former.icon;
            // Its name, unless another worker took it meanwhile.
            if !records.iter().any(|other| same_name(other, &former.name)) {
                record.name = former.name;
            }
        }
        ensure!(
            known.is_some() || records.len() < MAX_WORKERS,
            "This coordinator has {MAX_WORKERS} workers; remove one first"
        );
        // One joining again took its name when it first joined.
        let taken = |other: &&Record| same_name(other, &record.name) || other.id == record.id;
        if known.is_none()
            && let Some(other) = records.iter().find(taken)
        {
            bail!(
                "A worker named {} is enrolled; remove it first, or join with another --name",
                other.name
            );
        }
        ensure!(valid_worker_id(&record.id), "Not a worker id");
        record.token_sha256 = digest(token);
        if record.enrolled_ms == 0 {
            record.enrolled_ms = now_ms();
        }
        record.short()?;
        let id = record.id.clone();
        match known {
            Some(index) => records[index] = record,
            None => records.push(record),
        }
        self.former.lock().unwrap().retain(|former| former.id != id);
        self.save(&records)?;
        drop(records);
        // A link of its old token no longer holds it.
        self.live.lock().unwrap().remove(&id);
        self.changed();
        Ok(id)
    }

    /// The worker `id` whose token is `token`.
    fn authentic(records: &[Record], id: &str, token: &str) -> Option<usize> {
        let index = records.iter().position(|record| record.id == id)?;
        let given = digest(token);
        // Both are hex digests of one length: a plain comparison leaks nothing of the token.
        (records[index].token_sha256 == given).then_some(index)
    }

    /// Sets worker `id`'s icon, or with none its OS's default.
    pub fn set_icon(&self, id: &str, icon: Option<String>) -> Result<()> {
        if let Some(icon) = &icon {
            ensure!(
                vendetta_protocol::rpc::coordinator::worker_icon_valid(icon),
                "invalid icon: {icon:?} is neither one of {} nor one emoji",
                vendetta_protocol::rpc::coordinator::WORKER_ICONS.join(", ")
            );
        }
        let mut records = self.records.lock().unwrap();
        let Some(record) = records.iter_mut().find(|record| record.id == id) else {
            bail!("No worker {id} is enrolled");
        };
        if record.icon == icon {
            return Ok(());
        }
        record.icon = icon;
        self.save(&records)?;
        drop(records);
        self.changed();
        Ok(())
    }

    /// Worker `id`'s record, once its token checks.
    pub fn authenticated(&self, id: &str, token: &str) -> Option<Record> {
        let records = self.records.lock().unwrap();
        Self::authentic(&records, id, token).map(|index| records[index].clone())
    }

    /// Every enrolled worker's record.
    pub fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }

    /// Enrolled worker `id`'s record.
    pub(super) fn record(&self, id: &str) -> Option<Record> {
        let records = self.records.lock().unwrap();
        records.iter().find(|record| record.id == id).cloned()
    }

    /// Whether worker `id` is a run's.
    pub(super) fn is_run(&self, id: &str) -> bool {
        let records = self.records.lock().unwrap();
        records
            .iter()
            .any(|record| record.id == id && record.run.is_some())
    }

    /// Whether worker `id` is linked now.
    pub fn linked(&self, id: &str) -> bool {
        self.live.lock().unwrap().contains_key(id)
    }

    /// Refuses worker `id` while it is linked by a Vendetta older than calls
    /// between workers take ([`WORKERS_PROTOCOL`]): no call of theirs goes over
    /// that link, only what the coordinator itself tells it.
    pub fn current(&self, id: &str) -> Result<()> {
        let spoken = self.spoken.lock().unwrap().get(id).copied();
        ensure!(
            !self.linked(id) || spoken.is_none_or(|protocol| protocol >= WORKERS_PROTOCOL),
            "worker_unreachable: {} needs the update: its Vendetta is older than the coordinator's",
            self.name(id).unwrap_or_default()
        );
        Ok(())
    }

    /// Whether worker `id`'s last link speaks `protocol` or a newer one.
    pub(super) fn speaks(&self, id: &str, protocol: u32) -> bool {
        let spoken = self.spoken.lock().unwrap();
        spoken.get(id).is_some_and(|spoken| *spoken >= protocol)
    }

    /// A worker's `hello`: its link session, once its token checks.
    pub fn link(&self, hello: &LinkHello) -> Result<u64> {
        ensure!(
            (LINK_PROTOCOL_MIN..=LINK_PROTOCOL).contains(&hello.protocol),
            "This coordinator speaks link protocol {LINK_PROTOCOL_MIN}..={LINK_PROTOCOL}, not {}",
            hello.protocol
        );
        let mut records = self.records.lock().unwrap();
        let Some(index) = Self::authentic(&records, &hello.worker_id, &hello.token) else {
            bail!("Unknown worker or revoked token: join again");
        };
        // Checked before any of it is kept.
        let mut record = records[index].clone();
        record.version = hello.version.clone();
        record.revision = hello.revision.clone();
        record.build = hello.build.clone();
        record.app_url = hello.app_url.clone().filter(|_| !record.made());
        record.master_harness = hello.master_harness.clone();
        record.master_logins = hello.master_logins.clone();
        record.last_seen_ms = now_ms();
        record.short()?;
        records[index] = record;
        self.save(&records)?;
        drop(records);
        let session = self.next_session.fetch_add(1, Ordering::Relaxed);
        self.spoken
            .lock()
            .unwrap()
            .insert(hello.worker_id.clone(), hello.protocol);
        self.awaited.lock().unwrap().0.remove(&hello.worker_id);
        // A newer link of the same worker replaces the older, which then ends.
        self.live
            .lock()
            .unwrap()
            .insert(hello.worker_id.clone(), session);
        self.linked_at
            .lock()
            .unwrap()
            .insert(hello.worker_id.clone(), boot_now());
        self.changed();
        Ok(session)
    }

    /// Worker `id` told on its link `session` what its Master starts on now.
    pub fn master_start(&self, id: &str, session: u64, start: MasterStart) -> Result<()> {
        let mut records = self.records.lock().unwrap();
        let Some(record) = records.iter_mut().find(|record| record.id == id) else {
            return Ok(());
        };
        if !self.holds(id, session) {
            return Ok(());
        }
        record.master_harness = start.harness;
        record.master_logins = start.logins;
        self.save(&records)
    }

    /// Whether `session` still holds worker `id`: it was neither removed nor replaced.
    pub fn holds(&self, id: &str, session: u64) -> bool {
        self.live.lock().unwrap().get(id) == Some(&session)
    }

    /// The link of session `session` ended.
    pub fn unlink(&self, id: &str, session: u64) {
        {
            let mut live = self.live.lock().unwrap();
            if live.get(id) != Some(&session) {
                return;
            }
            live.remove(id);
        }
        let gone = (now_ms(), boot_now());
        self.gone.lock().unwrap().insert(id.to_owned(), gone);
        let mut records = self.records.lock().unwrap();
        if let Some(record) = records.iter_mut().find(|record| record.id == id) {
            record.last_seen_ms = now_ms();
            if let Err(error) = self.save(&records) {
                eprintln!("Coordinator: saving the registry: {error:#}");
            }
        }
        drop(records);
        self.changed();
    }

    /// Whether worker `id` runs on a host another worker made.
    pub fn provisioned(&self, id: &str) -> bool {
        self.records
            .lock()
            .unwrap()
            .iter()
            .any(|record| record.id == id && record.provisioned_by.is_some())
    }

    /// Enrolled worker `id`'s name.
    pub fn name(&self, id: &str) -> Option<String> {
        let records = self.records.lock().unwrap();
        let record = records.iter().find(|record| record.id == id)?;
        Some(record.name.clone())
    }

    /// The id of the enrolled worker `name`.
    pub fn id_of(&self, name: &str) -> Option<String> {
        let records = self.records.lock().unwrap();
        let record = records.iter().find(|record| record.name == name)?;
        Some(record.id.clone())
    }

    /// Whether worker `id` is enrolled directly as one of the owner's workers
    /// (not provisioned on another host).
    pub fn is_owner_worker(&self, id: &str) -> bool {
        self.records
            .lock()
            .unwrap()
            .iter()
            .any(|record| record.id == id && record.provisioned_by.is_none())
    }

    /// The workers on hosts other workers made.
    pub fn all_provisioned(&self) -> Vec<String> {
        let records = self.records.lock().unwrap();
        let made = records.iter().filter(|record| record.made());
        made.map(|record| record.id.clone()).collect()
    }

    /// The hosts workers made, for a rollout to leave out; `before` is what it
    /// knew of them, kept across the coordinator's restart.
    pub(super) fn left_out(&self, before: &[RolloutLeftOut]) -> Vec<RolloutLeftOut> {
        let spoken = self.spoken.lock().unwrap().clone();
        let records = self.records.lock().unwrap();
        let made = records.iter().filter(|record| record.made());
        made.map(|record| {
            let link_protocol = spoken.get(&record.id).copied().unwrap_or_else(|| {
                let known = before.iter().find(|host| host.id == record.id);
                known.map_or(LINK_PROTOCOL, |host| host.link_protocol)
            });
            let maker = records
                .iter()
                .find(|maker| Some(&maker.id) == record.provisioned_by.as_ref());
            RolloutLeftOut {
                id: record.id.clone(),
                name: record.name.clone(),
                made_by: maker.map(|maker| maker.name.clone()),
                run: record.run.is_some(),
                link_protocol,
                cut_off: link_protocol < WORKERS_PROTOCOL,
            }
        })
        .collect()
    }

    /// Refuses `what` for worker `id` when it runs on a host another worker
    /// made: such a worker is never sealed a synced credential, granted a
    /// lease, nor makes hosts itself.
    pub(crate) fn refuse_provisioned(&self, id: &str, what: &str) -> Result<()> {
        ensure!(
            !self.provisioned(id),
            "{}: worker {id} runs on a host another worker made, and {what}",
            vendetta_protocol::rpc::hosts::PROVISIONED_HOST
        );
        Ok(())
    }

    /// The workers `parent` made, and whether each is linked, else for how
    /// long it is not.
    pub fn provisioned_by(
        &self,
        parent: &str,
    ) -> Vec<vendetta_protocol::rpc::hosts::ProvisionedWorker> {
        let live = self.live.lock().unwrap().clone();
        let gone = self.gone.lock().unwrap().clone();
        let now = now_ms();
        self.records
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.provisioned_by.as_deref() == Some(parent))
            .map(|record| {
                let linked = live.contains_key(&record.id);
                // One that never linked, since it enrolled.
                let since = gone
                    .get(&record.id)
                    .map(|gone| gone.0)
                    .unwrap_or(self.opened_ms.max(record.enrolled_ms));
                vendetta_protocol::rpc::hosts::ProvisionedWorker {
                    id: record.id.clone(),
                    name: record.name.clone(),
                    linked,
                    unlinked_ms: if linked { 0 } else { now - since }.max(0).unsigned_abs(),
                }
            })
            .collect()
    }

    /// Unenrolls worker `id`, `by_owner` for good; false when there is none.
    pub fn remove(&self, id: &str, by_owner: bool) -> Result<bool> {
        let mut records = self.records.lock().unwrap();
        let Some(index) = records.iter().position(|record| record.id == id) else {
            return Ok(false);
        };
        let gone = records.remove(index);
        self.addresses.lock().unwrap().remove(id);
        // A run's never joins again: its machine is gone.
        if gone.run.is_none() {
            // Kept by its identity key: joining again, it is the same worker.
            let mut former = self.former.lock().unwrap();
            former.retain(|known| known.identity_pub != gone.identity_pub);
            former.push(Former {
                identity_pub: gone.identity_pub,
                id: gone.id,
                name: gone.name,
                icon: gone.icon,
                removed: by_owner,
            });
            let excess = former.len().saturating_sub(MAX_FORMER);
            former.drain(..excess);
        }
        self.save(&records)?;
        drop(records);
        self.live.lock().unwrap().remove(id);
        self.spoken.lock().unwrap().remove(id);
        self.changed();
        Ok(true)
    }

    /// Worker `id`, that left or was removed and has not joined again; never a
    /// run's, whose end removes it.
    pub(crate) fn former(&self, id: &str) -> Option<Former> {
        let former = self.former.lock().unwrap();
        former.iter().find(|one| one.id == id).cloned()
    }

    /// A worker leaving with its own token.
    pub fn leave(&self, id: &str, token: &str) -> Result<()> {
        let known = Self::authentic(&self.records.lock().unwrap(), id, token).is_some();
        ensure!(known, "Unknown worker or revoked token");
        self.remove(id, false).map(drop)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};

    fn registry_at(dir: &std::path::Path, revision: Option<&str>) -> Registry {
        let build = BuildInfo {
            version: "1".into(),
            revision: revision.map(str::to_owned),
            build: "b1".into(),
        };
        Registry::open(dir.join("workers.json"), build, Box::new(|_| {})).unwrap()
    }

    fn registry(dir: &std::path::Path) -> (Registry, Arc<AtomicUsize>) {
        let events = Arc::new(AtomicUsize::new(0));
        let counted = events.clone();
        let build = BuildInfo {
            version: "1".into(),
            revision: None,
            build: "b1".into(),
        };
        let registry = Registry::open(
            dir.join("workers.json"),
            build,
            Box::new(move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        (registry, events)
    }

    pub(in crate::coordinator) fn record(id: &str, name: &str) -> Record {
        Record {
            id: id.into(),
            name: name.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            identity_pub: format!("id-{name}"),
            seal_pub: "c2VhbA==".into(),
            ..Record::default()
        }
    }

    pub(in crate::coordinator) fn hello(id: &str, token: &str, build: &str) -> LinkHello {
        LinkHello {
            worker_id: id.into(),
            token: token.into(),
            protocol: LINK_PROTOCOL,
            version: "1".into(),
            revision: None,
            build: build.into(),
            app_url: None,
            master_harness: None,
            master_logins: None,
            plugins_state: None,
        }
    }

    #[test]
    fn a_link_tells_what_its_master_starts_on_only_while_it_holds_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let id = "0000000000000001";
        registry.enroll(record(id, "a"), id).unwrap();
        let start = |harness: &str| MasterStart {
            harness: Some(harness.into()),
            logins: None,
        };
        let old = registry.link(&hello(id, id, "b1")).unwrap();
        registry.master_start(id, old, start("claude")).unwrap();
        let said = || registry.records()[0].master_harness.clone();
        assert_eq!(said().as_deref(), Some("claude"));
        let new = registry.link(&hello(id, id, "b1")).unwrap();
        registry.master_start(id, new, start("codex")).unwrap();
        registry.master_start(id, old, start("late")).unwrap();
        assert_eq!(said().as_deref(), Some("codex"));
    }

    #[test]
    fn the_workers_linked_as_the_last_coordinator_stopped_are_awaited_until_they_link() {
        let dir = tempfile::tempdir().unwrap();
        let ids = ["0000000000000001", "0000000000000002", "0000000000000003"];
        let [a, b, gone] = ids;
        let (before, _) = registry(dir.path());
        for id in ids {
            before.enroll(record(id, id), id).unwrap();
        }
        for record in &mut *before.records.lock().unwrap() {
            record.last_seen_ms = i64::from(record.id == gone);
        }
        for id in [a, b] {
            before.link(&hello(id, id, "b1")).unwrap();
        }
        // Linked for long.
        for record in &mut *before.records.lock().unwrap() {
            record.last_seen_ms = 1;
        }
        before.stopping();

        let (after, _) = registry(dir.path());
        let awaited = || {
            let listed = after.list().into_iter();
            let awaited = listed.filter(|worker| worker.awaited);
            awaited.map(|worker| worker.id).collect::<Vec<_>>()
        };
        assert_eq!(awaited(), [a, b]);
        let session = after.link(&hello(a, a, "b1")).unwrap();
        assert_eq!(awaited(), [b]);
        // Away again, it is just that.
        after.unlink(a, session);
        assert_eq!(awaited(), [b]);
        // Not forever.
        after.awaited.lock().unwrap().1 = Instant::now();
        assert!(awaited().is_empty());
    }

    #[test]
    fn a_worker_joining_again_with_its_identity_keeps_its_id_and_name() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let a = "00112233aabbccdd";
        assert_eq!(registry.enroll(record(a, "a"), "token-a").unwrap(), a);
        // Enrolled still: the same worker, a new token, the old refused.
        // The same identity, joining under another name.
        let mut again = record("0000000000000001", "renamed");
        again.identity_pub = "id-a".into();
        assert_eq!(registry.enroll(again.clone(), "token-2").unwrap(), a);
        assert!(registry.link(&hello(a, "token-a", "b1")).is_err());
        registry.link(&hello(a, "token-2", "b1")).unwrap();
        assert_eq!(registry.records().len(), 1);
        assert_eq!(registry.records()[0].name, "a");
        // Left, then joining again: its id and name come back, kept across a restart.
        assert!(registry.leave(a, "token-2").is_ok());
        assert!(registry.records().is_empty());
        let (registry, _) = self::registry(dir.path());
        again.id = "0000000000000002".into();
        assert_eq!(registry.enroll(again, "token-3").unwrap(), a);
        assert_eq!(registry.records()[0].name, "a");
        // Another identity never takes its name.
        for name in ["a", "A"] {
            let mut other = record("0000000000000003", name);
            other.identity_pub = "id-other".into();
            let refused = registry.enroll(other, "x").unwrap_err().to_string();
            assert!(
                refused.contains("A worker named a is enrolled"),
                "{refused}"
            );
        }
        assert_eq!(
            registry
                .enroll(record("0000000000000003", "b"), "x")
                .unwrap(),
            "0000000000000003"
        );
    }

    #[test]
    fn a_name_taken_meanwhile_in_another_case_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let (a, b) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        registry.enroll(record(a, "desk"), "token-a").unwrap();
        registry.leave(a, "token-a").unwrap();
        registry.enroll(record(b, "Desk"), "token-b").unwrap();
        let mut again = record("0000000000000001", "laptop");
        again.identity_pub = "id-desk".into();
        assert_eq!(registry.enroll(again, "token-2").unwrap(), a);
        let names: Vec<_> = registry.records().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["Desk", "laptop"]);
    }

    #[test]
    fn a_workers_icon_is_kept_through_a_restart_and_joining_again() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let a = "00112233aabbccdd";
        registry.enroll(record(a, "a"), "token-a").unwrap();
        let version = registry.version();
        registry.set_icon(a, Some("🦀".into())).unwrap();
        assert!(registry.version() > version, "every link hears it");
        assert!(registry.set_icon(a, Some("rocket".into())).is_err());
        assert!(registry.set_icon("ffeeddccbbaa9988", None).is_err());
        let (registry, _) = self::registry(dir.path());
        assert_eq!(registry.list()[0].icon.as_deref(), Some("🦀"));
        // Joining again, enrolled or after leaving, it keeps its icon.
        let mut again = record("0000000000000001", "a");
        again.identity_pub = "id-a".into();
        registry.enroll(again.clone(), "token-2").unwrap();
        assert_eq!(registry.list()[0].icon.as_deref(), Some("🦀"));
        registry.leave(a, "token-2").unwrap();
        registry.enroll(again, "token-3").unwrap();
        assert_eq!(registry.list()[0].icon.as_deref(), Some("🦀"));
        registry.set_icon(a, None).unwrap();
        assert_eq!(registry.list()[0].icon, None);
    }

    #[test]
    fn only_an_app_address_that_answers_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let a = "00112233aabbccdd";
        registry.enroll(record(a, "a"), "token-a").unwrap();
        let url = "wss://a.example/v1";
        let mut said = hello(a, "token-a", "b1");
        said.app_url = Some(url.into());
        let session = registry.link(&said).unwrap();
        let listed = || registry.list()[0].app_url.clone();
        assert_eq!(registry.app_addresses(), [(a.to_owned(), url.to_owned())]);
        // Never seen to answer: one miss is enough, and every link hears it.
        let start = Instant::now();
        let version = registry.version();
        registry.address_checked(a, url, false, start);
        assert_eq!(listed(), None);
        assert!(registry.version() > version);
        registry.address_checked(a, url, true, start);
        assert_eq!(listed().as_deref(), Some(url));
        // Once it answered, a restart of its app costs it nothing.
        let version = registry.version();
        for round in 1..ADDRESS_MISSES {
            // Several links within a moment each check it: one miss.
            for _ in 0..5 {
                registry.address_checked(a, url, false, start + MISS_SPACING * round);
            }
        }
        assert_eq!(listed().as_deref(), Some(url));
        assert_eq!(registry.version(), version);
        registry.address_checked(a, url, false, start + MISS_SPACING * ADDRESS_MISSES);
        assert_eq!(listed(), None);
        // Another address is judged anew.
        said.app_url = Some("wss://a.example:8743/v1".into());
        registry.link(&said).unwrap();
        assert_eq!(listed(), said.app_url);
        // One not linked, as a laptop asleep, is not checked and keeps its address.
        registry.unlink(a, session + 1);
        assert!(registry.app_addresses().is_empty());
        assert_eq!(listed(), said.app_url);
    }

    #[test]
    fn a_pass_checks_each_address_once_until_it_is_due_again() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let a = "00112233aabbccdd";
        registry.enroll(record(a, "a"), "token-a").unwrap();
        // Nothing publishes its port yet.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = port.local_addr().unwrap();
        drop(port);
        let mut said = hello(a, "token-a", "b1");
        said.app_url = Some(format!("ws://{address}/v1"));
        registry.link(&said).unwrap();
        let mut checked = HashMap::new();
        let hour = Duration::from_secs(3600);
        let mut pass = |retry| {
            super::super::serve::check_due(&registry, &mut checked, (hour, retry), &|| ());
            registry.list()[0].app_url.clone()
        };
        assert_eq!(pass(hour), None);
        // Published: seen by the retry of a first miss, not before.
        let port = std::net::TcpListener::bind(address).unwrap();
        let app = std::thread::spawn(move || {
            tungstenite::accept(port.accept().unwrap().0).unwrap();
        });
        assert_eq!(pass(hour), None);
        assert_eq!(pass(Duration::ZERO), said.app_url);
        app.join().unwrap();
    }

    #[test]
    fn a_made_host_has_no_app_address_nor_release_key() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = registry(dir.path());
        let (owner, host) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        registry.enroll(record(owner, "owner"), "token-a").unwrap();
        let made = Record {
            provisioned_by: Some(owner.into()),
            ..record(host, "host")
        };
        registry.enroll(made, "token-b").unwrap();
        for (id, token) in [(owner, "token-a"), (host, "token-b")] {
            let mut hello = hello(id, token, "b1");
            hello.app_url = Some(format!("wss://{id}.example/v1"));
            registry.link(&hello).unwrap();
        }
        let addresses = |registry: &Registry| -> Vec<(String, Option<String>)> {
            registry
                .list()
                .into_iter()
                .map(|worker| (worker.name, worker.app_url))
                .collect()
        };
        let only_the_owners = [
            ("host".to_owned(), None),
            (
                "owner".to_owned(),
                Some(format!("wss://{owner}.example/v1")),
            ),
        ];
        assert_eq!(addresses(&registry), only_the_owners);
        // Nor does its key sign what the coordinator installs.
        assert_eq!(registry.release_keys(), ["id-owner"]);
        // An address a file still holds is neither listed nor kept.
        let path = dir.path().join("workers.json");
        let mut file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for worker in file["workers"].as_array_mut().unwrap() {
            worker["app_url"] =
                format!("wss://{}.example/v1", worker["id"].as_str().unwrap()).into();
        }
        write_private(&path, &serde_json::to_vec(&file).unwrap()).unwrap();
        let (registry, _) = self::registry(dir.path());
        assert_eq!(addresses(&registry), only_the_owners);
        registry.set_icon(owner, Some("cloud".into())).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains(&format!("wss://{host}"))
        );
    }

    #[test]
    fn workers_link_with_their_token_only_and_removal_revokes_it() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, events) = registry(dir.path());
        let (a, b) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        registry.enroll(record(a, "a"), "token-a").unwrap();
        registry.enroll(record(b, "b"), "token-b").unwrap();
        // Another worker by a taken name.
        let mut other = record("0000000000000001", "a");
        other.identity_pub = "id-other".into();
        assert!(registry.enroll(other, "x").is_err());
        // Only digests are kept.
        let saved = std::fs::read_to_string(dir.path().join("workers.json")).unwrap();
        assert!(!saved.contains("token-a") && saved.contains(&digest("token-a")));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("workers.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(registry.link(&hello(a, "token-b", "b1")).is_err());
        let mut wrong = hello(a, "token-a", "b1");
        wrong.protocol = LINK_PROTOCOL + 1;
        assert!(registry.link(&wrong).is_err());
        wrong.protocol = LINK_PROTOCOL_MIN - 1;
        assert!(registry.link(&wrong).is_err());
        let mut old = hello(a, "token-a", "b1");
        old.protocol = LINK_PROTOCOL_MIN;
        let old_session = registry.link(&old).unwrap();
        registry.unlink(a, old_session);
        let session = registry.link(&hello(a, "token-a", "b1")).unwrap();
        registry.link(&hello(b, "token-b", "b0")).unwrap();
        let listed = registry.list();
        assert_eq!(
            listed
                .iter()
                .map(|w| (w.name.as_str(), w.state, w.outdated))
                .collect::<Vec<_>>(),
            [
                ("a", WorkerState::Linked, false),
                ("b", WorkerState::Linked, true)
            ]
        );
        // A newer link replaces the older; the older's end changes nothing.
        let newer = registry.link(&hello(a, "token-a", "b1")).unwrap();
        assert!(!registry.holds(a, session) && registry.holds(a, newer));
        registry.unlink(a, session);
        assert_eq!(registry.list()[0].state, WorkerState::Linked);
        registry.unlink(a, newer);
        assert_eq!(registry.list()[0].state, WorkerState::Unreachable);
        assert!(registry.remove(b, true).unwrap());
        assert!(registry.link(&hello(b, "token-b", "b1")).is_err());
        assert!(registry.leave(a, "token-b").is_err());
        registry.leave(a, "token-a").unwrap();
        assert!(registry.list().is_empty());
        assert!(events.load(Ordering::Relaxed) >= 6);
        // The file read again holds what was saved.
        let (again, _) = super::tests::registry(dir.path());
        assert!(again.list().is_empty());
    }

    #[test]
    fn a_worker_on_the_same_commit_is_current_whatever_its_build() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry_at(dir.path(), Some("r1"));
        let (a, b) = ("000000000000000a", "000000000000000b");
        registry.enroll(record(a, "a"), "token-a").unwrap();
        registry.enroll(record(b, "b"), "token-b").unwrap();
        registry
            .link(&LinkHello {
                revision: Some("r1".into()),
                ..hello(a, "token-a", "b2")
            })
            .unwrap();
        registry
            .link(&LinkHello {
                revision: Some("r0".into()),
                ..hello(b, "token-b", "b1")
            })
            .unwrap();
        let listed = registry.list();
        assert_eq!(
            listed
                .iter()
                .map(|w| (w.name.as_str(), w.outdated))
                .collect::<Vec<_>>(),
            [("a", false), ("b", true)]
        );
    }

    #[test]
    fn without_a_revision_on_either_side_builds_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry_at(dir.path(), Some("r1"));
        let (a, b, c, d) = (
            "000000000000000a",
            "000000000000000b",
            "000000000000000c",
            "000000000000000d",
        );
        registry.enroll(record(a, "a"), "token-a").unwrap();
        registry.enroll(record(b, "b"), "token-b").unwrap();
        registry.enroll(record(c, "c"), "token-c").unwrap();
        registry.enroll(record(d, "d"), "token-d").unwrap();
        registry.link(&hello(a, "token-a", "b1")).unwrap();
        registry.link(&hello(b, "token-b", "b2")).unwrap();
        registry
            .link(&LinkHello {
                revision: Some(String::new()),
                ..hello(c, "token-c", "b2")
            })
            .unwrap();
        let listed = registry.list();
        assert_eq!(
            listed
                .iter()
                .map(|w| (w.name.as_str(), w.outdated))
                .collect::<Vec<_>>(),
            [("a", false), ("b", true), ("c", true), ("d", false)]
        );

        let dir_none = tempfile::tempdir().unwrap();
        let (registry, _) = self::registry(dir_none.path());
        registry.enroll(record(a, "a"), "token-a").unwrap();
        registry.enroll(record(b, "b"), "token-b").unwrap();
        registry.enroll(record(c, "c"), "token-c").unwrap();
        registry
            .link(&LinkHello {
                revision: Some("r1".into()),
                ..hello(a, "token-a", "b1")
            })
            .unwrap();
        registry
            .link(&LinkHello {
                revision: Some("r1".into()),
                ..hello(b, "token-b", "b2")
            })
            .unwrap();
        let listed = registry.list();
        assert_eq!(
            listed
                .iter()
                .map(|w| (w.name.as_str(), w.outdated))
                .collect::<Vec<_>>(),
            [("a", false), ("b", true), ("c", false)]
        );
    }
}
