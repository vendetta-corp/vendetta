//! What a run-once plugin needs to go on elsewhere (docs/coordinator.md,
//! "Jobs that run once"): the state files its worker mirrors here, `plugin-state/`, one
//! record a job with the epoch it was written at. A worker puts what changed
//! (`plugin_state_put`) and the next holder reads it (`plugin_state_get`),
//! both under the job's fence. Which files a job has is its plugin's manifest
//! (`vendetta_plugins::Keeps`).

use super::leases::Leases;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_plugins::{MAX_STATE_FILES, kept, plain_name, shipped_manifest};
use vendetta_protocol::rpc::coordinator::{Lease, job_plugin};
use vendetta_protocol_rt::write_private;

/// A job's state isn't here yet: its earlier holder has still to hand it in.
pub const STATE_AWAITED: &str = "state_awaited";

/// The most a file holds, unpacked: the chat router's own limit.
pub const MAX_FILE: u64 = 8 * 1024 * 1024;
/// The most a job's files hold together, unpacked.
pub const MAX_JOB: u64 = 16 * 1024 * 1024;
/// A record as stored: packed files, should none pack at all.
const MAX_RECORD: u64 = 3 * MAX_JOB;

/// Whether `job` may keep files: a shipped plugin's whose manifest names some, or any of a
/// plugin Vendetta does not ship, of which there is no table here.
pub fn keeps(job: &str) -> bool {
    match job_plugin(job) {
        Some(name) if shipped_manifest(name).is_none() => true,
        _ => kept(job).is_some(),
    }
}

/// Whether the record of `job` may have a file `name`.
fn may_hold(job: &str, name: &str) -> bool {
    match kept(job) {
        Some((keeps, owner)) => keeps.holds(owner, name),
        None => keeps(job) && plain_name(name),
    }
}

/// A file as it travels and is kept. A file kept as a credential's name
/// would be another variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// Gzip, then base64.
    Gz(String),
}

impl Content {
    pub fn pack(raw: &[u8]) -> Result<Self> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(raw)?;
        Ok(Self::Gz(STANDARD.encode(gzip.finish()?)))
    }

    pub fn unpack(&self) -> Result<Vec<u8>> {
        let Self::Gz(packed) = self;
        let packed = STANDARD.decode(packed).context("A file's base64")?;
        let mut raw = Vec::new();
        GzDecoder::new(packed.as_slice())
            .take(MAX_FILE + 1)
            .read_to_end(&mut raw)
            .context("A file's gzip")?;
        ensure!(raw.len() as u64 <= MAX_FILE, "A file holds at most 8 MiB");
        Ok(raw)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    content: Option<Content>,
    /// Unpacked.
    len: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    epoch: u64,
    files: BTreeMap<String, Entry>,
}

/// A record as `plugin_state_get` gives it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub epoch: u64,
    pub files: BTreeMap<String, Content>,
}

pub struct PluginState {
    dir: PathBuf,
    /// The jobs that were held before this coordinator kept their state, and
    /// by whom: until that worker hands it in, no other starts from its own.
    /// Held while a record is read or written.
    awaited: Mutex<BTreeMap<String, String>>,
}

impl PluginState {
    /// `grants` are the leases as this start found them. The first start of
    /// all awaits their state.
    pub fn open(dir: PathBuf, grants: &[Lease]) -> Result<Self> {
        vendetta_protocol_rt::private_state_directory(&dir)?;
        let path = dir.join("awaited.json");
        let awaited = if path.exists() {
            vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?
        } else {
            let awaited: BTreeMap<String, String> = grants
                .iter()
                .filter(|grant| kept(&grant.job).is_some() && !grant.holder.is_empty())
                .map(|grant| (grant.job.clone(), grant.holder.clone()))
                .collect();
            write_private(&path, &serde_json::to_vec(&awaited)?)?;
            awaited
        };
        Ok(Self {
            dir,
            awaited: Mutex::new(awaited),
        })
    }

    fn path(&self, job: &str) -> PathBuf {
        let hash: String = Sha256::digest(job.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.dir.join(format!("{hash}.json"))
    }

    fn load(path: &Path) -> Result<Record> {
        vendetta_protocol_rt::load_json(path, MAX_RECORD)
    }

    /// Worker `from` puts what changed of `job`'s files; none removes one.
    /// The worker awaited hands in whether or not it still holds the job. Any
    /// put ends the wait: what is kept then is newer than its files.
    pub fn put(
        &self,
        leases: &Leases,
        from: &str,
        job: &str,
        epoch: u64,
        files: BTreeMap<String, Option<Content>>,
    ) -> Result<()> {
        ensure!(keeps(job), "{job} keeps no state");
        for name in files.keys() {
            ensure!(may_hold(job, name), "{name:?} is no file of {job}");
        }
        let mut awaited = self.awaited.lock().unwrap();
        let hands_in = awaited.get(job).is_some_and(|holder| holder == from);
        let epoch = match leases.fence(job, from, epoch) {
            Ok(()) => epoch,
            // From before every grant made since.
            Err(_) if hands_in => 0,
            Err(error) => return Err(error),
        };
        let path = self.path(job);
        let mut record = Self::load(&path)?;
        record.epoch = epoch;
        for (name, content) in files {
            match content {
                Some(content) => {
                    let len = content.unpack()?.len() as u64;
                    let content = Some(content);
                    record.files.insert(name, Entry { content, len });
                }
                None => {
                    record.files.remove(&name);
                }
            }
        }
        ensure!(
            kept(job).is_some() || record.files.len() <= MAX_STATE_FILES,
            "{job} keeps at most {MAX_STATE_FILES} files"
        );
        ensure!(
            record.files.values().map(|file| file.len).sum::<u64>() <= MAX_JOB,
            "The files of {job} hold at most 16 MiB"
        );
        write_private(&path, &serde_json::to_vec(&record)?)?;
        if awaited.remove(job).is_some() {
            write_private(
                &self.dir.join("awaited.json"),
                &serde_json::to_vec(&*awaited)?,
            )?;
        }
        Ok(())
    }

    /// `job`'s record for its holder `from`: none when there is none, or one
    /// without files. `name` gives an enrolled worker's name.
    pub fn get(
        &self,
        leases: &Leases,
        from: &str,
        job: &str,
        epoch: u64,
        name: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Kept>> {
        let awaited = self.awaited.lock().unwrap();
        leases.fence(job, from, epoch)?;
        // A removed worker hands nothing in any more.
        if let Some(holder) = awaited.get(job).filter(|holder| *holder != from)
            && let Some(holder) = name(holder)
        {
            anyhow::bail!("{STATE_AWAITED}: {job} waits for {holder} to hand its state in");
        }
        let record = Self::load(&self.path(job))?;
        let files: BTreeMap<String, Content> = record
            .files
            .into_iter()
            .filter_map(|(name, file)| Some((name, file.content?)))
            .collect();
        Ok((!files.is_empty()).then_some(Kept {
            epoch: record.epoch,
            files,
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Put {
    job: String,
    epoch: u64,
    files: BTreeMap<String, Option<Content>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    job: String,
    epoch: u64,
}

/// A linked worker's call on its link, as worker `from`.
pub fn serve(
    coordinator: &super::serve::Coordinator,
    from: &str,
    method: &str,
    params: &Value,
) -> Result<Option<Value>> {
    let (store, leases) = (&coordinator.plugin_state, &coordinator.leases);
    Ok(Some(match method {
        "plugin_state_put" => {
            let put = Put::deserialize(params)?;
            store.put(leases, from, &put.job, put.epoch, put.files)?;
            json!({})
        }
        "plugin_state_get" => {
            let get = Get::deserialize(params)?;
            let record = store.get(leases, from, &get.job, get.epoch, |id| {
                coordinator.registry.name(id)
            })?;
            json!({ "record": record })
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            leases::Facts,
            who_runs::{Computer, Linked},
        },
        *,
    };
    use std::{collections::HashSet, time::Duration};
    use vendetta_base::{
        placement::Place,
        settings::placement::{Kind, Os},
    };
    use vendetta_protocol::rpc::coordinator::{LeasesSync, WantedJob};

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";
    const JOB: &str = "chat:telegram:42";
    const FILE: &str = "messaging-telegram-7-42.json";

    fn files(name: &str, raw: &[u8]) -> BTreeMap<String, Option<Content>> {
        BTreeMap::from([(name.to_owned(), Some(Content::pack(raw).unwrap()))])
    }

    fn open(path: PathBuf) -> Leases {
        Leases::open(path, Duration::ZERO).unwrap()
    }

    /// `worker` is granted the job, `at` seconds after the coordinator started.
    fn grant(leases: &Leases, worker: &str, at: u64) -> u64 {
        grant_of(leases, JOB, worker, at)
    }

    fn grant_of(leases: &Leases, job: &str, worker: &str, at: u64) -> u64 {
        let computer = |id: &str| Computer {
            id: id.into(),
            place: Place {
                name: id.into(),
                worker: id.into(),
                os: Os::Linux,
                tags: Vec::new(),
                kind: Kind::Host,
            },
            made: false,
            old: false,
            master: false,
            enrolled_ms: 0,
            link: Linked::Since(Duration::ZERO),
        };
        let own = HashSet::new();
        let facts = Facts {
            fleet: vec![computer(A), computer(B)],
            rules: &[],
            own: &own,
        };
        let said = LeasesSync {
            held: Vec::new(),
            wants: vec![WantedJob {
                job: job.into(),
                lacks: None,
            }],
        };
        let at = Duration::from_secs(at);
        let answer = leases.sync(worker, said, &facts, at, 0).unwrap();
        let lease = &answer.jobs[0].lease;
        assert_eq!(lease.holder, worker);
        lease.epoch
    }

    #[test]
    fn a_job_of_an_unshipped_plugin_held_before_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path().join("leases.json"));
        let first = grant_of(&leases, "pager", A, 100);
        let store = PluginState::open(dir.path().join("plugin-state"), &leases.all()).unwrap();
        leases.release(A, "pager", first).unwrap();
        let second = grant_of(&leases, "pager", B, 300);
        let named = |_: &str| Some("one".to_owned());
        assert!(
            store
                .get(&leases, B, "pager", second, named)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_job_keeps_what_its_manifest_names_and_an_unshipped_ones_any_plain_name() {
        assert!(may_hold(JOB, FILE) && may_hold(JOB, &format!("{FILE}.cursors")));
        for (job, name) in [
            (JOB, "messaging-discord-7-42.json"),
            (JOB, "messaging-telegram-7-43.json"),
            ("telegram", FILE),
            ("telegram-group", "other.json"),
            ("ntfy", "state.json"),
            ("refresh:claude", "state.json"),
            ("pager", "../state.json"),
            ("pager", ".hidden"),
            ("pager", "a\nb"),
        ] {
            assert!(!may_hold(job, name), "{job} {name:?}");
        }
        assert!(may_hold("telegram-group", "state.json") && may_hold("pager", "any.db"));
        assert!(may_hold("chat:pager:me", "any.db"));

        let dir = tempfile::tempdir().unwrap();
        let leases = Leases::open(dir.path().join("leases.json"), Duration::ZERO).unwrap();
        let store = PluginState::open(dir.path().join("plugin-state"), &[]).unwrap();
        let epoch = grant_of(&leases, "pager", A, 100_000);
        let put = |names: std::ops::Range<usize>| {
            let files = names
                .flat_map(|at| files(&format!("{at}.json"), b"{}"))
                .collect();
            store.put(&leases, A, "pager", epoch, files)
        };
        put(0..MAX_STATE_FILES).unwrap();
        let more = put(MAX_STATE_FILES..MAX_STATE_FILES + 1).unwrap_err();
        assert!(format!("{more:#}").contains("at most 16"), "{more:#}");
    }

    #[test]
    fn only_the_holder_writes_and_only_the_jobs_own_files_within_limits() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path().join("leases.json"));
        let store = PluginState::open(dir.path().join("plugin-state"), &[]).unwrap();
        let named = |_: &str| Some("one".to_owned());
        let epoch = grant(&leases, A, 100);
        store
            .put(&leases, A, JOB, epoch, files(FILE, b"{}"))
            .unwrap();
        for (worker, epoch) in [(B, epoch), (A, epoch + 1)] {
            let error = store.put(&leases, worker, JOB, epoch, files(FILE, b"[]"));
            assert!(format!("{:#}", error.unwrap_err()).starts_with("lease_stale"));
            assert!(store.get(&leases, worker, JOB, epoch, named).is_err());
        }
        for name in [
            "state.json",
            "../messaging-telegram-7-42.json",
            "messaging-telegram-7-43.json",
            "messaging-discord-7-42.json",
            "messaging-telegram-7-42.media",
            ".messaging-telegram-7-42.json",
        ] {
            assert!(
                store
                    .put(&leases, A, JOB, epoch, files(name, b"{}"))
                    .is_err()
            );
        }
        let cursors = format!("{FILE}.cursors");
        assert!(may_hold(JOB, &cursors) && !keeps("forges"));
        let big = vec![0; MAX_FILE as usize + 1];
        assert!(
            store
                .put(&leases, A, JOB, epoch, files(FILE, &big))
                .is_err()
        );
        let full = vec![0; MAX_FILE as usize];
        let two = [FILE, &cursors].map(|name| files(name, &full));
        for one in two {
            store.put(&leases, A, JOB, epoch, one).unwrap();
        }
        let third = files("messaging-telegram-8-42.json", b"{}");
        assert!(store.put(&leases, A, JOB, epoch, third).is_err());
        let gone = BTreeMap::from([(cursors, None)]);
        store.put(&leases, A, JOB, epoch, gone).unwrap();
        let kept = store.get(&leases, A, JOB, epoch, named).unwrap().unwrap();
        assert_eq!(kept.epoch, epoch);
        assert_eq!(kept.files.keys().collect::<Vec<_>>(), [FILE]);
    }

    #[test]
    fn a_put_by_the_holder_ends_the_wait_for_a_removed_worker() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path().join("leases.json"));
        let first = grant(&leases, A, 100);
        let folder = dir.path().join("plugin-state");
        let store = PluginState::open(folder.clone(), &leases.all()).unwrap();
        leases.release(A, JOB, first).unwrap();
        let second = grant(&leases, B, 300);
        // A is removed, so B puts; A joins again with its old files.
        assert!(
            store
                .get(&leases, B, JOB, second, |_| None)
                .unwrap()
                .is_none()
        );
        store
            .put(&leases, B, JOB, second, files(FILE, b"[2]"))
            .unwrap();
        let store = PluginState::open(folder, &leases.all()).unwrap();
        assert!(store.put(&leases, A, JOB, 0, files(FILE, b"[1]")).is_err());
        let kept = store.get(&leases, B, JOB, second, |_| None).unwrap();
        assert_eq!(kept.unwrap().files[FILE].unpack().unwrap(), b"[2]");
    }

    #[test]
    fn a_job_held_before_waits_for_its_holder_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let leases = open(dir.path().join("leases.json"));
        let first = grant(&leases, A, 100);
        let folder = dir.path().join("plugin-state");
        PluginState::open(folder.clone(), &leases.all()).unwrap();
        // A lets it lapse and B takes it; a restart awaits A still.
        leases.release(A, JOB, first).unwrap();
        let second = grant(&leases, B, 300);
        let store = PluginState::open(folder, &leases.all()).unwrap();
        let named = |_: &str| Some("one".to_owned());
        let error = store.get(&leases, B, JOB, second, named).unwrap_err();
        assert!(format!("{error:#}").starts_with(STATE_AWAITED), "{error:#}");
        // Removed, A is waited for no more.
        assert!(
            store
                .get(&leases, B, JOB, second, |_| None)
                .unwrap()
                .is_none()
        );
        // A hands in though it holds nothing; once.
        store.put(&leases, A, JOB, 0, files(FILE, b"{}")).unwrap();
        let kept = store.get(&leases, B, JOB, second, named).unwrap().unwrap();
        assert_eq!(kept.epoch, 0);
        assert!(store.put(&leases, A, JOB, 0, files(FILE, b"{}")).is_err());
    }
}
