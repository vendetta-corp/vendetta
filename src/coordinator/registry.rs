//! The enrolled workers: `workers.json` in the coordinator's state, private,
//! with each worker's public keys and its token's digest only, and which of
//! them are linked now.

use super::{digest, now_ms, write_private};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use vendetta_protocol::{
    BuildInfo, Event,
    rpc::coordinator::{LINK_PROTOCOL, LinkHello, Worker, WorkerState, valid_worker_id},
};

/// The most workers one coordinator enrolls.
pub const MAX_WORKERS: usize = 64;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    workers: Vec<Record>,
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

pub struct Registry {
    path: PathBuf,
    records: Mutex<Vec<Record>>,
    /// Linked workers: the link session that holds each.
    live: Mutex<HashMap<String, u64>>,
    next_session: AtomicU64,
    /// When each worker's last link ended, since this coordinator started.
    gone: Mutex<HashMap<String, i64>>,
    /// When each linked worker's link began.
    linked_at: Mutex<HashMap<String, i64>>,
    opened_ms: i64,
    build: BuildInfo,
    publish: Publish,
}

impl Registry {
    pub fn open(path: PathBuf, build: BuildInfo, publish: Publish) -> Result<Self> {
        let records = match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice::<File>(&bytes)
                    .with_context(|| format!("Read {}", path.display()))?
                    .workers
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
        };
        Ok(Self {
            path,
            records: Mutex::new(records),
            live: Mutex::default(),
            next_session: AtomicU64::new(1),
            gone: Mutex::default(),
            linked_at: Mutex::default(),
            opened_ms: now_ms(),
            build,
            publish,
        })
    }

    fn save(&self, records: &[Record]) -> Result<()> {
        let file = File {
            workers: records.to_vec(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }

    /// Tells `list_workers` subscribers: something they show changed.
    pub fn changed(&self) {
        (self.publish)(&Event::Workers);
    }

    pub fn build(&self) -> &BuildInfo {
        &self.build
    }

    /// Every enrolled worker, as `list_workers` answers.
    /// Each enrolled worker's id, name, and public sealing key (base64).
    pub fn seal_keys(&self) -> Vec<(String, String, String)> {
        self.records
            .lock()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    record.id.clone(),
                    record.name.clone(),
                    record.seal_pub.clone(),
                )
            })
            .collect()
    }

    pub fn list(&self) -> Vec<Worker> {
        let live = self.live.lock().unwrap().clone();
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
                state: if live.contains_key(&record.id) {
                    WorkerState::Linked
                } else {
                    WorkerState::Unreachable
                },
                last_seen_ms: record.last_seen_ms,
                build: BuildInfo {
                    version: record.version.clone(),
                    revision: record.revision.clone(),
                    build: record.build.clone(),
                },
                outdated: !record.build.is_empty() && record.build != self.build.build,
                app_url: record.app_url.clone(),
                machines: Vec::new(),
                leases: Vec::new(),
            })
            .collect();
        workers.sort_by(|a, b| a.name.cmp(&b.name));
        workers
    }

    /// The workers as leases see them: which are linked, since when the
    /// others are gone, and the Master's worker: `master`, its id, as
    /// `master.rs` resolves it.
    pub fn fleet(&self, master: Option<&str>) -> super::leases::Fleet {
        let live = self.live.lock().unwrap().clone();
        let gone = self.gone.lock().unwrap().clone();
        let linked_at = self.linked_at.lock().unwrap().clone();
        let records = self.records.lock().unwrap();
        // The Master's worker, as `master.rs` alone decides it.
        let preferred = master
            .and_then(|master| records.iter().find(|record| record.id == master))
            .map(|record| record.id.clone());
        super::leases::Fleet {
            gone_since_ms: records
                .iter()
                .filter(|record| !live.contains_key(&record.id))
                .map(|record| {
                    let since = gone.get(&record.id).copied().unwrap_or(self.opened_ms);
                    (record.id.clone(), since)
                })
                .collect(),
            linked_since_ms: linked_at
                .into_iter()
                .filter(|(id, _)| live.contains_key(id))
                .collect(),
            linked: live.into_keys().collect(),
            preferred,
        }
    }

    /// Records a new worker; `token` is kept as its digest only.
    pub fn enroll(&self, mut record: Record, token: &str) -> Result<()> {
        let mut records = self.records.lock().unwrap();
        ensure!(
            records.len() < MAX_WORKERS,
            "This coordinator has {MAX_WORKERS} workers; remove one first"
        );
        ensure!(
            !records.iter().any(|known| known.name == record.name),
            "A worker named {} is enrolled; remove it first, or join with another --name",
            record.name
        );
        ensure!(valid_worker_id(&record.id), "Not a worker id");
        record.token_sha256 = digest(token);
        record.enrolled_ms = now_ms();
        records.push(record);
        self.save(&records)?;
        drop(records);
        self.changed();
        Ok(())
    }

    /// The worker `id` whose token is `token`.
    fn authentic(records: &[Record], id: &str, token: &str) -> Option<usize> {
        let index = records.iter().position(|record| record.id == id)?;
        let given = digest(token);
        // Both are hex digests of one length: a plain comparison leaks nothing of the token.
        (records[index].token_sha256 == given).then_some(index)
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

    /// Whether worker `id` is linked now.
    pub fn linked(&self, id: &str) -> bool {
        self.live.lock().unwrap().contains_key(id)
    }

    /// A worker's `hello`: its link session, once its token checks.
    pub fn link(&self, hello: &LinkHello) -> Result<u64> {
        ensure!(
            hello.protocol == LINK_PROTOCOL,
            "This coordinator speaks link protocol {LINK_PROTOCOL}, not {}",
            hello.protocol
        );
        let mut records = self.records.lock().unwrap();
        let Some(index) = Self::authentic(&records, &hello.worker_id, &hello.token) else {
            bail!("Unknown worker or revoked token: join again");
        };
        let record = &mut records[index];
        record.version = hello.version.clone();
        record.revision = hello.revision.clone();
        record.build = hello.build.clone();
        record.app_url = hello.app_url.clone();
        record.last_seen_ms = now_ms();
        self.save(&records)?;
        drop(records);
        let session = self.next_session.fetch_add(1, Ordering::Relaxed);
        // A newer link of the same worker replaces the older, which then ends.
        self.live
            .lock()
            .unwrap()
            .insert(hello.worker_id.clone(), session);
        self.linked_at
            .lock()
            .unwrap()
            .insert(hello.worker_id.clone(), now_ms());
        self.changed();
        Ok(session)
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
        self.gone.lock().unwrap().insert(id.to_owned(), now_ms());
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

    /// Unenrolls worker `id`; false when there is none.
    pub fn remove(&self, id: &str) -> Result<bool> {
        let mut records = self.records.lock().unwrap();
        let before = records.len();
        records.retain(|record| record.id != id);
        if records.len() == before {
            return Ok(false);
        }
        self.save(&records)?;
        drop(records);
        self.live.lock().unwrap().remove(id);
        self.changed();
        Ok(true)
    }

    /// A worker leaving with its own token.
    pub fn leave(&self, id: &str, token: &str) -> Result<()> {
        let known = Self::authentic(&self.records.lock().unwrap(), id, token).is_some();
        ensure!(known, "Unknown worker or revoked token");
        self.remove(id).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};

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

    fn record(id: &str, name: &str) -> Record {
        Record {
            id: id.into(),
            name: name.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            identity_pub: "aWQ=".into(),
            seal_pub: "c2VhbA==".into(),
            ..Record::default()
        }
    }

    fn hello(id: &str, token: &str, build: &str) -> LinkHello {
        LinkHello {
            worker_id: id.into(),
            token: token.into(),
            protocol: LINK_PROTOCOL,
            version: "1".into(),
            revision: None,
            build: build.into(),
            app_url: None,
        }
    }

    #[test]
    fn workers_link_with_their_token_only_and_removal_revokes_it() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, events) = registry(dir.path());
        let (a, b) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        registry.enroll(record(a, "a"), "token-a").unwrap();
        registry.enroll(record(b, "b"), "token-b").unwrap();
        assert!(
            registry
                .enroll(record("0000000000000001", "a"), "x")
                .is_err()
        );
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
        wrong.protocol += 1;
        assert!(registry.link(&wrong).is_err());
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
        assert!(registry.remove(b).unwrap());
        assert!(registry.link(&hello(b, "token-b", "b1")).is_err());
        assert!(registry.leave(a, "token-b").is_err());
        registry.leave(a, "token-a").unwrap();
        assert!(registry.list().is_empty());
        assert!(events.load(Ordering::Relaxed) >= 6);
        // The file read again holds what was saved.
        let (again, _) = super::tests::registry(dir.path());
        assert!(again.list().is_empty());
    }
}
