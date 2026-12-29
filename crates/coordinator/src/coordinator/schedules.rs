//! Schedules on the coordinator (docs/coordinator.md, "Schedules"): every
//! enrolled worker's, kept in `schedules.json`, each with the one worker
//! that fires it. Workers change them here first (`schedules_commit`, each
//! change checked against the record as the worker last saw it) and cache
//! them from the `schedules` line. A target tells each claim and outcome
//! (`schedules_claim`) at its epoch, which rises whenever the target moves,
//! so a worker that is no longer the target is refused `lease_stale`.
//!
//! The target: a project schedule's place names it (`WORKER` or
//! `WORKER/SANDBOX`; `host` or `SANDBOX` is the place of the worker that made
//! it), and on that worker the place is its own again (`Target::place`); a
//! plugin's schedule, its plugin's lease holder, else the worker whose
//! plugin last kept it; a project file's, the worker that has the file; one
//! by folder (`cwd`, a folder on one host), the worker that made it; a
//! project schedule with no place, the Master's worker, on the project's
//! default place there.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Mutex,
};
use vendetta_protocol::rpc::coordinator::LEASE_STALE;
use vendetta_protocol_rt::write_private;
use vendetta_scheduler::{Committed, Record, Target};

/// A change worker asked for was made from a record that has changed since.
pub(crate) const SCHEDULE_CONFLICT: &str = "schedule_conflict";
/// Schedules the coordinator keeps for all its workers at once.
const MAX_ENTRIES: usize = 8192;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    record: Record,
    /// The worker that made it, or whose plugin or file keeps it.
    origin: String,
    /// A plugin's schedule: its plugin's lease job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    job: Option<String>,
    /// It runs where it was made: a schedule by folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    here: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    version: u64,
    /// The last target epoch of each schedule id, kept past its removal.
    #[serde(default)]
    epochs: BTreeMap<String, u64>,
    #[serde(default)]
    entries: Vec<Entry>,
}

/// What a schedule's target is found from.
#[derive(Default)]
pub struct Fleet {
    /// Each enrolled worker's id, by name.
    pub names: HashMap<String, String>,
    /// The Master's worker.
    pub master: Option<String>,
    /// Each held lease's holder, by job.
    pub holders: HashMap<String, String>,
    /// The worker each chat that ever moved is at, by its conversation; none while it moves.
    pub homes: HashMap<String, Option<String>>,
}

/// One change as a worker sends it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: String,
    before: Option<Record>,
    after: Option<Record>,
    #[serde(default)]
    job: Option<String>,
}

pub struct Schedules {
    path: PathBuf,
    file: Mutex<File>,
}

/// `record` without what the coordinator alone sets.
fn bare(record: &Record) -> Record {
    Record {
        target: None,
        ..record.clone()
    }
}

impl Schedules {
    pub fn open(path: PathBuf) -> Result<Self> {
        let file = vendetta_protocol_rt::load_json::<File>(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            file: Mutex::new(file),
        })
    }

    fn save(&self, file: &mut File) -> Result<()> {
        file.version += 1;
        write_private(&self.path, &serde_json::to_vec(&*file)?)
    }

    /// Rises with every change.
    pub fn version(&self) -> u64 {
        self.file.lock().unwrap().version
    }

    /// Every schedule, at the version they were read at.
    pub fn records(&self) -> (u64, Vec<Record>) {
        let file = self.file.lock().unwrap();
        (
            file.version,
            file.entries.iter().map(|e| e.record.clone()).collect(),
        )
    }

    /// Worker `caller`'s changes, all or none: each from the record as it is
    /// here, its target found anew.
    pub fn commit(
        &self,
        caller: &str,
        params: serde_json::Value,
        fleet: &Fleet,
    ) -> Result<Committed> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Commit {
            changes: Vec<Change>,
        }
        let Commit { changes } = serde_json::from_value(params).context("schedules_commit")?;
        let mut file = self.file.lock().unwrap();
        let mut entries = file.entries.clone();
        let mut kept = Vec::new();
        for change in changes {
            let at = entries
                .iter()
                .position(|e| e.record.schedule.id == change.id);
            ensure!(
                at.map(|at| bare(&entries[at].record)) == change.before.as_ref().map(bare),
                "{SCHEDULE_CONFLICT}: schedule {} changed meanwhile; look again and retry",
                change.id
            );
            let Some(after) = change.after else {
                if let Some(at) = at {
                    entries.remove(at);
                }
                continue;
            };
            ensure!(
                after.schedule.id == change.id,
                "A change names its own schedule"
            );
            vendetta_scheduler::validate(&after.schedule)?;
            if let Some((worker, _)) = after
                .schedule
                .placement
                .as_ref()
                .and_then(|placement| placement.place.as_deref()?.split_once('/'))
            {
                ensure!(
                    fleet.names.contains_key(worker),
                    "place_unknown: no worker {worker} is enrolled"
                );
            }
            let plugin = after.schedule.plugin.is_some();
            let entry = match at {
                Some(at) => {
                    let entry = &mut entries[at];
                    // A plugin's schedule follows the worker whose plugin keeps it.
                    if plugin {
                        entry.origin = caller.to_owned();
                        entry.job = change.job;
                    }
                    entry.record = Record {
                        target: entry.record.target.clone(),
                        ..after
                    };
                    entry
                }
                None => {
                    ensure!(entries.len() < MAX_ENTRIES, "Schedule limit reached");
                    entries.push(Entry {
                        // A folder is on the host it was made on.
                        here: by_folder(&after),
                        record: Record {
                            target: None,
                            ..after
                        },
                        origin: caller.to_owned(),
                        job: change.job.filter(|_| plugin),
                    });
                    entries.last_mut().expect("pushed")
                }
            };
            kept.push(entry.record.schedule.id.clone());
        }
        file.entries = entries;
        retarget(&mut file, fleet);
        self.save(&mut file)?;
        Ok(Committed {
            version: file.version,
            records: file
                .entries
                .iter()
                .filter(|entry| kept.contains(&entry.record.schedule.id))
                .map(|entry| entry.record.clone())
                .collect(),
        })
    }

    /// Worker `caller` claimed `record`'s run, or tells its outcome: kept
    /// only while it is the target at that epoch. The version after it.
    pub fn claim(&self, caller: &str, params: serde_json::Value) -> Result<u64> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Claim {
            record: Record,
        }
        let Claim { record } = serde_json::from_value(params).context("schedules_claim")?;
        let mut file = self.file.lock().unwrap();
        let id = &record.schedule.id;
        let Some(entry) = file
            .entries
            .iter_mut()
            .find(|e| e.record.schedule.id == *id)
        else {
            bail!("{LEASE_STALE}: schedule {id} is no longer kept");
        };
        let claimed = record
            .target
            .as_ref()
            .map(|target| (target.worker.as_str(), target.epoch));
        match &entry.record.target {
            Some(target) if claimed == Some((caller, target.epoch)) && target.worker == caller => {}
            Some(target) => bail!(
                "{LEASE_STALE}: schedule {id} runs at epoch {} on {}",
                target.epoch,
                if target.worker == caller {
                    "this worker"
                } else {
                    "another worker"
                }
            ),
            None => bail!("{LEASE_STALE}: schedule {id} runs on no worker now"),
        }
        vendetta_scheduler::ran_as(&mut entry.record, &record);
        self.save(&mut file)?;
        Ok(file.version)
    }

    /// Finds each schedule's target again: the Master or a lease moved, or
    /// a worker left. Whether any moved.
    pub(crate) fn retarget(&self, fleet: &Fleet) -> Result<bool> {
        let mut file = self.file.lock().unwrap();
        if !retarget(&mut file, fleet) {
            return Ok(false);
        }
        self.save(&mut file)?;
        Ok(true)
    }
}

/// A schedule of the owner's by folder, not by project: its `cwd` (and an
/// exact conversation it names) is on the worker that made it.
fn by_folder(record: &Record) -> bool {
    let schedule = &record.schedule;
    schedule.placement.is_none() && schedule.plugin.is_none() && schedule.source.is_none()
}

/// `place` as the fleet names it: the worker it is on, if `WORKER` or
/// `WORKER/SANDBOX` names an enrolled one, and the place as that worker
/// names it (`host`, or its sandbox). `host` and `SANDBOX` name no worker.
/// A worker's name wins over a sandbox of the same name.
pub(crate) fn fleet_place<'a>(
    place: &'a str,
    names: &'a HashMap<String, String>,
) -> Option<(&'a str, &'a str)> {
    match vendetta_projects::places::parse(place, |name| names.contains_key(name)) {
        vendetta_projects::places::Place::Worker { worker, place } => {
            Some((names[worker].as_str(), place))
        }
        vendetta_projects::places::Place::Own(_) => None,
    }
}

/// The worker `entry` runs on now, and a project schedule's place there.
fn target_of(entry: &Entry, fleet: &Fleet) -> Option<(String, Option<String>)> {
    let schedule = &entry.record.schedule;
    let known = |id: &str| fleet.names.values().any(|known| known == id);
    let origin = || known(&entry.origin).then(|| entry.origin.clone());
    // One that prompts a chat fires where that is.
    if schedule.plugin.is_none()
        && schedule.source.is_none()
        && let Some(session) = entry.record.target()
        && let Some(home) =
            (fleet.homes).get(&vendetta_protocol::logged_key(&schedule.provider, session))
    {
        let place = schedule.placement.as_ref();
        let place = place.and_then(|placement| placement.place.as_ref());
        let there = place.map(|_| vendetta_protocol::rpc::projects::HOST.to_owned());
        return home.clone().filter(|id| known(id)).map(|id| (id, there));
    }
    let worker = if schedule.plugin.is_some() {
        entry
            .job
            .as_ref()
            .and_then(|job| fleet.holders.get(job))
            .cloned()
            .or_else(origin)
    } else if schedule.source.is_some() || entry.here {
        origin()
    } else {
        match schedule
            .placement
            .as_ref()
            .and_then(|placement| placement.place.as_deref())
        {
            Some(place) => {
                return match fleet_place(place, &fleet.names) {
                    Some((id, there)) => Some((id.to_owned(), Some(there.to_owned()))),
                    None => origin().map(|id| (id, Some(place.to_owned()))),
                };
            }
            None => fleet.master.clone(),
        }
    };
    worker.map(|worker| (worker, None))
}

/// Moves each schedule whose target changed, at a higher epoch. Whether any moved.
fn retarget(file: &mut File, fleet: &Fleet) -> bool {
    let mut moved = false;
    let File {
        epochs, entries, ..
    } = file;
    for entry in entries.iter_mut() {
        let now = target_of(entry, fleet);
        let current = entry
            .record
            .target
            .as_ref()
            .map(|t| (t.worker.clone(), t.place.clone()));
        if current == now {
            continue;
        }
        moved = true;
        let same_worker = current.as_ref().map(|c| &c.0) == now.as_ref().map(|n| &n.0);
        entry.record.target = now.map(|(worker, place)| {
            let epoch = epochs.entry(entry.record.schedule.id.clone()).or_default();
            // Its place there changed only: the same worker at the same epoch.
            if !same_worker || *epoch == 0 {
                *epoch += 1;
            }
            Target {
                worker,
                epoch: *epoch,
                place,
            }
        });
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn fleet(master: Option<&str>, holders: &[(&str, &str)]) -> Fleet {
        Fleet {
            names: [("a", A), ("b", B)]
                .map(|(name, id)| (name.to_owned(), id.to_owned()))
                .into(),
            master: master.map(str::to_owned),
            holders: holders
                .iter()
                .map(|(job, holder)| ((*job).to_owned(), (*holder).to_owned()))
                .collect(),
            homes: HashMap::new(),
        }
    }

    /// With a place, a project schedule on it; with none, one by folder.
    fn record(id: &str, place: Option<&str>, plugin: Option<&str>) -> Record {
        let mut schedule = json!({"id": id, "cron": "* * * * *", "enabled": true,
            "provider": "fixture", "session_id": null, "session_file": null, "cwd": "/tmp",
            "tmux_session": "t", "prompt": "p", "plugin": plugin});
        if let Some(place) = place {
            schedule["project_id"] = json!("git:example.org/p");
            schedule["place"] = json!(place);
        }
        serde_json::from_value(json!({
            "schedule": schedule,
            "created_minute": 0, "last_claimed_minute": null, "last_outcome": null,
        }))
        .unwrap()
    }

    fn put(schedules: &Schedules, caller: &str, record: Record, fleet: &Fleet) -> Result<Record> {
        let before = schedules
            .records()
            .1
            .into_iter()
            .find(|known| known.schedule.id == record.schedule.id);
        let job = record
            .schedule
            .plugin
            .as_ref()
            .map(|_| "personal-hub".to_owned());
        let changes = json!({"changes": [{"id": record.schedule.id, "before": before,
            "after": record, "job": job}]});
        Ok(schedules.commit(caller, changes, fleet)?.records.remove(0))
    }

    fn on(worker: &str, epoch: u64, place: Option<&str>) -> Option<Target> {
        Some(Target {
            worker: worker.into(),
            epoch,
            place: place.map(str::to_owned),
        })
    }

    #[test]
    fn each_schedule_has_one_target_and_its_epoch_rises_when_it_moves() {
        let dir = tempfile::tempdir().unwrap();
        let schedules = Schedules::open(dir.path().join("schedules.json")).unwrap();
        let both = fleet(Some(A), &[]);
        // A place on a worker runs there as that worker's own place; a place
        // of no worker's, on the worker that made it.
        let on_b = put(&schedules, A, record("on-b", Some("b/lab"), None), &both).unwrap();
        assert_eq!(on_b.target, on(B, 1, Some("lab")));
        let b_host = put(&schedules, A, record("b-host", Some("b"), None), &both).unwrap();
        assert_eq!(b_host.target, on(B, 1, Some("host")));
        let a_lab = put(&schedules, A, record("a-lab", Some("lab"), None), &both).unwrap();
        assert_eq!(a_lab.target, on(A, 1, Some("lab")));
        // A project's with no place: the Master's worker, on its default place.
        let mut master = record("master", Some("x"), None);
        master.schedule.placement.as_mut().unwrap().place = None;
        let master = put(&schedules, B, master, &both).unwrap();
        assert_eq!(master.target, on(A, 1, None));
        // One by folder: the worker that made it, the Master moving or not.
        let folder = put(&schedules, B, record("folder", None, None), &both).unwrap();
        assert_eq!(folder.target, on(B, 1, None));
        // A plugin's runs where its lease is held, else where it was kept.
        let hub = put(&schedules, B, record("hub-x", None, Some("hub")), &both).unwrap();
        assert_eq!(hub.target, on(B, 1, None));
        assert!(
            schedules
                .retarget(&fleet(Some(A), &[("personal-hub", A)]))
                .unwrap()
        );
        let target = |id: &str| {
            let (_, records) = schedules.records();
            records
                .into_iter()
                .find(|r| r.schedule.id == id)
                .unwrap()
                .target
        };
        assert_eq!(target("hub-x"), on(A, 2, None));
        // The Master moves: so does the project's with no place, and only it.
        let moved = fleet(Some(B), &[("personal-hub", A)]);
        assert!(schedules.retarget(&moved).unwrap());
        assert!(!schedules.retarget(&moved).unwrap());
        assert_eq!(target("master"), on(B, 2, None));
        assert_eq!(target("on-b"), on(B, 1, Some("lab")));
        assert_eq!(target("folder"), on(B, 1, None));
        // An exact conversation's is by folder too.
        let mut exact = record("exact", None, None);
        exact.schedule.session_id = Some("s".into());
        assert_eq!(
            put(&schedules, A, exact, &moved).unwrap().target,
            on(A, 1, None)
        );
        // Of a chat that moved, it fires where that is, and nowhere on the way.
        let mut moves = moved;
        let chat = vendetta_protocol::logged_key("fixture", "s");
        for (home, target_now) in [
            (None, None),
            (Some(B.to_owned()), on(B, 2, None)),
            (Some(A.to_owned()), on(A, 3, None)),
        ] {
            moves.homes.insert(chat.clone(), home);
            schedules.retarget(&moves).unwrap();
            assert_eq!(target("exact"), target_now);
        }
        let moved = fleet(Some(B), &[("personal-hub", A)]);
        // A worker's place no worker has is refused.
        let refused = put(&schedules, A, record("x", Some("c/lab"), None), &moved).unwrap_err();
        assert!(
            format!("{refused:#}").starts_with("place_unknown"),
            "{refused:#}"
        );
        // The epochs survive a restart.
        let again = Schedules::open(dir.path().join("schedules.json")).unwrap();
        assert_eq!(again.records().1.len(), 7);
        assert_eq!(again.version(), schedules.version());
    }

    #[test]
    fn a_change_from_a_record_since_changed_conflicts_and_a_stale_claim_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let schedules = Schedules::open(dir.path().join("schedules.json")).unwrap();
        let both = fleet(Some(A), &[]);
        let kept = put(&schedules, A, record("on-b", Some("b"), None), &both).unwrap();
        // B claims at its epoch: kept, its run-state only.
        let mut claim = kept.clone();
        claim.last_claimed_minute = Some(7);
        claim.schedule.prompt = "not a claim's to change".into();
        let version = schedules.claim(B, json!({"record": claim})).unwrap();
        assert_eq!(version, schedules.version());
        let now = schedules.records().1.remove(0);
        assert_eq!(now.last_claimed_minute, Some(7));
        assert_eq!(now.schedule.prompt, "p");
        // A is not its target; nor is B at another epoch.
        for (worker, epoch) in [(A, 1), (B, 2)] {
            let mut stale = kept.clone();
            stale.target = Some(Target {
                worker: worker.into(),
                epoch,
                place: None,
            });
            let error = schedules
                .claim(worker, json!({"record": stale}))
                .unwrap_err();
            assert!(format!("{error:#}").starts_with(LEASE_STALE), "{error:#}");
        }
        // A change made from the record before the claim conflicts.
        let mut edit = kept.clone();
        edit.schedule.enabled = false;
        let changes = json!({"changes": [{"id": "on-b", "before": kept, "after": edit}]});
        let error = schedules.commit(A, changes, &both).unwrap_err();
        assert!(
            format!("{error:#}").starts_with(SCHEDULE_CONFLICT),
            "{error:#}"
        );
        // Removed, its claims are stale.
        let removal = json!({"changes": [{"id": "on-b", "before": now, "after": null}]});
        schedules.commit(A, removal, &both).unwrap();
        let mut late = kept;
        late.target = Some(Target {
            worker: B.into(),
            epoch: 1,
            place: None,
        });
        let error = schedules.claim(B, json!({"record": late})).unwrap_err();
        assert!(format!("{error:#}").starts_with(LEASE_STALE), "{error:#}");
    }
}
