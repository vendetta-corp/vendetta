//! Coordinator schedule caching, claim synchronization, project-file sync, and plugin schedules.

use crate::state::{
    MAX_SCHEDULES, Paths, State, heard, known_harness, schedule_id, validate, validate_new,
};
use crate::{Agents, Record, Schedule, parse_at};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Instant;

/// One schedule as a change found it and left it; `None` for none.
#[derive(Clone, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub before: Option<Record>,
    pub after: Option<Record>,
}

/// What the coordinator said of a claim.
#[derive(Debug, PartialEq, Eq)]
pub enum Claimed {
    /// It has it, at its `version`.
    Recorded { version: u64 },
    /// It could not be reached: the claim is kept and told on relink.
    Offline,
    /// It refused: this worker is not the record's target at that epoch.
    Stale(String),
}

/// What changed from `before` to `after`, by schedule id.
pub(crate) fn changes(before: &[Record], after: &[Record]) -> Vec<Change> {
    let old: std::collections::HashMap<&str, &Record> = before
        .iter()
        .map(|record| (record.schedule.id.as_str(), record))
        .collect();
    let new: std::collections::HashSet<&str> = after
        .iter()
        .map(|record| record.schedule.id.as_str())
        .collect();
    let mut changes: Vec<Change> = after
        .iter()
        .filter(|record| old.get(record.schedule.id.as_str()) != Some(record))
        .map(|record| Change {
            id: record.schedule.id.clone(),
            before: old.get(record.schedule.id.as_str()).map(|r| (*r).clone()),
            after: Some(record.clone()),
        })
        .collect();
    changes.extend(
        before
            .iter()
            .filter(|record| !new.contains(record.schedule.id.as_str()))
            .map(|record| Change {
                id: record.schedule.id.clone(),
                before: Some(record.clone()),
                after: None,
            }),
    );
    changes
}

/// What the coordinator answers a commit: its version after it, and the
/// changed records as it keeps them, each with its target.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Committed {
    pub version: u64,
    pub records: Vec<Record>,
}

/// Saves `state`, which held `before`: alone, to `state.json`; with a
/// coordinator, recorded there first, each record's target as it answered.
pub(crate) fn store(
    agents: &dyn Agents,
    paths: &Paths,
    before: &[Record],
    state: &mut State,
) -> Result<()> {
    let changes = match agents.coordinated() {
        Some(_) => changes(before, &state.records),
        None => Vec::new(),
    };
    if !changes.is_empty() {
        let committed = agents.commit(&changes)?;
        // Each change heard at its version, a delete too, so an older word
        // arriving after keeps it.
        for change in &changes {
            heard(state, &change.id, committed.version);
        }
        for kept in committed.records {
            if let Some(record) = state
                .records
                .iter_mut()
                .find(|record| record.schedule.id == kept.schedule.id)
            {
                *record = kept;
            }
        }
    }
    paths.save("state.json", state)
}

/// Whether this worker fires `record`: alone, every one; with a
/// coordinator, only those it is the target of.
pub(crate) fn fires_here(me: Option<&str>, record: &Record) -> bool {
    me.is_none_or(|me| {
        record
            .target
            .as_ref()
            .is_some_and(|target| target.worker == me)
    })
}

/// The coordinator's records, `version`, taken into this worker's cache.
/// A record whose claim the coordinator has not heard keeps this worker's
/// runs; one this worker added, edited, deleted, or claimed and the
/// coordinator heard past `version` stays as this worker has it. An older
/// version than the cache holds changes nothing. The first
/// time, this worker's own schedules are recorded with the coordinator
/// first. Whether the cache changed.
pub fn cache(agents: &dyn Agents, version: u64, records: Vec<Record>) -> Result<bool> {
    cache_at(agents, &Paths::new()?, version, records)
}

pub(crate) fn cache_at(
    agents: &dyn Agents,
    paths: &Paths,
    version: u64,
    records: Vec<Record>,
) -> Result<bool> {
    let me = agents.coordinated().context("No coordinator")?;
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    if state.coordinator.as_deref() != Some(me.as_str()) {
        // Joined: what this worker kept alone becomes the coordinator's.
        let known: std::collections::HashSet<&str> =
            records.iter().map(|r| r.schedule.id.as_str()).collect();
        let own: Vec<Change> = state
            .records
            .iter()
            .filter(|record| !known.contains(record.schedule.id.as_str()))
            .map(|record| Change {
                id: record.schedule.id.clone(),
                before: None,
                after: Some(Record {
                    target: None,
                    ..record.clone()
                }),
            })
            .collect();
        let mut records = records;
        let mut version = version;
        if !own.is_empty() {
            let committed = agents.commit(&own)?;
            version = version.max(committed.version);
            records.extend(committed.records);
        }
        state.coordinator = Some(me);
        state.version = version;
        state.records = records;
        state.unsynced.clear();
        state.heard.clear();
        paths.save("state.json", &state)?;
        return Ok(true);
    }
    if version <= state.version {
        return Ok(false);
    }
    let heard_later = |id: &str| state.heard.get(id).is_some_and(|at| *at > version);
    let local = |id: &str| state.records.iter().find(|local| local.schedule.id == id);
    let mut records: Vec<Record> = records
        .into_iter()
        .filter_map(|mut record| {
            let id = record.schedule.id.clone();
            match (heard_later(&id), local(&id)) {
                // Heard later, the local copy is the coordinator's own from
                // then, a committed edit included; without one, it was
                // deleted then.
                (true, Some(local)) => Some(local.clone()),
                (true, None) => None,
                // An unsynced claim only adds its runs.
                (false, Some(local)) if state.unsynced.contains(&id) => {
                    ran_as(&mut record, local);
                    Some(record)
                }
                (false, _) => Some(record),
            }
        })
        .collect();
    // Added here and heard later: the older word does not have it yet.
    let added: Vec<Record> = state
        .records
        .iter()
        .filter(|local| heard_later(&local.schedule.id))
        .filter(|local| !records.iter().any(|r| r.schedule.id == local.schedule.id))
        .cloned()
        .collect();
    records.extend(added);
    state
        .unsynced
        .retain(|id| records.iter().any(|r| r.schedule.id == *id));
    state.heard.retain(|_, at| *at > version);
    state.version = version;
    let changed = state.records != records;
    state.records = records;
    paths.save("state.json", &state)?;
    Ok(changed)
}

/// `record` with `runs`' claims and outcome: what a target's claim tells.
pub fn ran_as(record: &mut Record, runs: &Record) {
    record.last_claimed_minute = runs.last_claimed_minute;
    record.last_claimed_at = runs.last_claimed_at.clone();
    record.last_outcome = runs.last_outcome.clone();
    record.recovery_needed = runs.recovery_needed;
    record.conversation = runs.conversation.clone();
    record.schedule.enabled = record.schedule.enabled && runs.schedule.enabled;
}

/// Tells the coordinator the claims it has not heard, on relink: each
/// recorded or refused leaves the list; one it cannot take yet stays.
pub fn sync_claims(agents: &dyn Agents) -> Result<()> {
    sync_claims_at(agents, &Paths::new()?)
}

pub(crate) fn sync_claims_at(agents: &dyn Agents, paths: &Paths) -> Result<()> {
    if paths.state()?.unsynced.is_empty() {
        return Ok(());
    }
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    let pending = std::mem::take(&mut state.unsynced);
    for id in pending {
        let Some(record) = state.records.iter().find(|r| r.schedule.id == id) else {
            continue;
        };
        match agents.claim(record) {
            Claimed::Recorded { version } => heard(&mut state, &id, version),
            Claimed::Stale(error) => eprintln!("Schedule {id}: a claim made offline: {error}"),
            Claimed::Offline => state.unsynced.push(id),
        }
    }
    paths.save("state.json", &state)
}

/// This worker left its coordinator: it keeps the schedules it was the
/// target of, as its own again, and forgets the others.
pub fn left(me: &str) -> Result<()> {
    left_at(&Paths::new()?, me)
}

pub(crate) fn left_at(paths: &Paths, me: &str) -> Result<()> {
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    if state.coordinator.is_none() {
        return Ok(());
    }
    state.records.retain(|record| fires_here(Some(me), record));
    for record in &mut state.records {
        record.target = None;
    }
    state.coordinator = None;
    state.version = 0;
    state.unsynced.clear();
    state.heard.clear();
    paths.save("state.json", &state)
}

/// Keeps `folder`'s file schedules as `desired` says, its whole set: new ones
/// added (a one-off already past added as done), changed ones given the new
/// configuration only, and the rest removed. `None` removes them all. A pause,
/// claims, recovery, and a reusing schedule's conversation stay. Whether
/// anything changed.
///
/// With a coordinator, a file's schedules run on the worker that has it:
/// another worker's of the same folder are left alone, and an id one of
/// them holds is not added here.
///
/// A run holds the state for minutes: it is waited for until `until`, then
/// this is refused as [`NotYet`](crate::NotYet), nothing changed.
pub fn sync_file(
    agents: &dyn Agents,
    folder: &str,
    desired: Option<Vec<Schedule>>,
    until: Instant,
) -> Result<bool> {
    let paths = Paths::new()?;
    let _lock = paths.lock_until("state.lock", until)?;
    let mut state = paths.state()?;
    let before = state.records.clone();
    let me = agents.coordinated();
    let (others, mine): (Vec<Record>, Vec<Record>) = std::mem::take(&mut state.records)
        .into_iter()
        .partition(|record| record.schedule.source.is_some() && !fires_here(me.as_deref(), record));
    state.records = mine;
    let changed = sync_file_in(&mut state, folder, desired, Utc::now().timestamp())?;
    state.records.retain(|record| {
        !others
            .iter()
            .any(|other| other.schedule.id == record.schedule.id)
    });
    state.records.extend(others);
    if changed {
        store(agents, &paths, &before, &mut state)?;
    }
    Ok(changed)
}

pub(crate) fn sync_file_in(
    state: &mut State,
    folder: &str,
    desired: Option<Vec<Schedule>>,
    now: i64,
) -> Result<bool> {
    let desired = desired.unwrap_or_default();
    for schedule in &desired {
        validate(schedule)?;
        ensure!(
            schedule
                .source
                .as_ref()
                .is_some_and(|source| source.folder == folder),
            "A project file schedule belongs to its own folder"
        );
    }
    let ours = |record: &Record| {
        record
            .schedule
            .source
            .as_ref()
            .is_some_and(|source| source.folder == folder)
    };
    let wanted: std::collections::HashSet<&str> = desired.iter().map(|s| s.id.as_str()).collect();
    let before = state.records.len();
    state
        .records
        .retain(|record| !ours(record) || wanted.contains(record.schedule.id.as_str()));
    let mut changed = state.records.len() != before;
    // A schedule the file no longer has may come back as new; other
    // folders' retired schedules stay retired.
    let ours_prefix = schedule_id(folder, "");
    state
        .retired
        .retain(|id| !id.starts_with(&ours_prefix) || wanted.contains(id.as_str()));
    for mut schedule in desired {
        if let Some(record) = state
            .records
            .iter_mut()
            .find(|record| record.schedule.id == schedule.id)
        {
            ensure!(
                record.schedule.source.is_some(),
                "A project file schedule collides with another schedule"
            );
            let mut next = schedule.clone();
            next.enabled = record.schedule.enabled;
            // A one-off done at its old time runs at its new one.
            if next.at != record.schedule.at
                && record.last_claimed_at.is_some()
                && record.last_claimed_at == record.schedule.at
                && !record.recovery_needed
            {
                next.enabled = true;
            }
            if next != record.schedule {
                let keep = next.reuse
                    && record.schedule.reuse
                    && next.provider == record.schedule.provider
                    && next.cwd == record.schedule.cwd;
                if !keep {
                    record.conversation = None;
                }
                record.schedule = next;
                changed = true;
            }
            continue;
        }
        if state.retired.contains(&schedule.id) {
            continue;
        }
        ensure!(
            state
                .records
                .iter()
                .filter(|r| r.schedule.plugin.is_none())
                .count()
                < MAX_SCHEDULES,
            "Schedule limit reached"
        );
        // A one-off whose time passed before it was added never runs.
        let past = schedule
            .at
            .as_deref()
            .map(parse_at)
            .transpose()?
            .is_some_and(|at| at.timestamp() <= now);
        if past {
            schedule.enabled = false;
        }
        state.records.push(Record {
            last_claimed_at: if past { schedule.at.clone() } else { None },
            schedule,
            created_minute: now.div_euclid(60),
            last_claimed_minute: None,
            last_outcome: None,
            recovery_needed: false,
            conversation: None,
            target: None,
        });
        changed = true;
    }
    Ok(changed)
}

/// Schedules one plugin keeps at once.
pub const MAX_PLUGIN_SCHEDULES: usize = 256;

/// A supervised plugin adds or replaces one of its schedules
/// (`schedule_upsert`): its record afterwards. The core never prunes a
/// plugin's schedules; the plugin removes them.
pub fn plugin_upsert(
    agents: &dyn Agents,
    plugin: &str,
    schedule: Value,
) -> Result<vendetta_protocol::rpc::plugins::PluginSchedule> {
    let paths = Paths::new()?;
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    let before = state.records.clone();
    let (mut changed, result) =
        plugin_upsert_in(agents, &mut state, plugin, schedule, Utc::now().timestamp())?;
    // With a coordinator, the worker whose plugin keeps it runs it: an
    // upsert from a new holder moves it here, as a change.
    if let Some(me) = agents.coordinated()
        && let Some(record) = state
            .records
            .iter_mut()
            .find(|r| r.schedule.id == result.id)
        && !fires_here(Some(&me), record)
    {
        record.target = None;
        changed = true;
    }
    if changed {
        store(agents, &paths, &before, &mut state)?;
    }
    Ok(result)
}

pub(crate) fn plugin_upsert_in(
    agents: &dyn Agents,
    state: &mut State,
    plugin: &str,
    schedule: Value,
    now: i64,
) -> Result<(bool, vendetta_protocol::rpc::plugins::PluginSchedule)> {
    let mut schedule: Schedule = serde_json::from_value(schedule).context("Read the schedule")?;
    ensure!(
        schedule.source.is_none(),
        "A plugin's schedule has no source"
    );
    ensure!(
        schedule
            .plugin
            .as_deref()
            .is_none_or(|named| named == plugin),
        "A plugin keeps only its own schedules"
    );
    schedule.plugin = Some(plugin.to_owned());
    validate_new(agents, &schedule)
        .and_then(|()| known_harness(agents, &schedule))
        .with_context(|| {
            format!("A plugin's schedule id begins with {plugin}- and checks as any schedule")
        })?;
    let view = |record: &Record| vendetta_protocol::rpc::plugins::PluginSchedule {
        id: record.schedule.id.clone(),
        schedule: serde_json::to_value(&record.schedule).unwrap_or_default(),
        last_claimed_at: record.last_claimed_at.clone(),
        recovery_needed: record.recovery_needed,
        last_outcome: record.last_outcome.as_ref().map(|outcome| {
            vendetta_protocol::rpc::plugins::ScheduleOutcome {
                at_ms: outcome.at_ms,
                occurrence: outcome.occurrence.clone(),
                status: outcome.status.clone(),
                finished: outcome.finished,
            }
        }),
    };
    if let Some(record) = state
        .records
        .iter_mut()
        .find(|record| record.schedule.id == schedule.id)
    {
        ensure!(
            record.schedule.plugin.as_deref() == Some(plugin),
            "schedule_taken: {} is another's schedule",
            schedule.id
        );
        let mut next = schedule;
        // A one-off already claimed at this time never runs again, and one
        // blocked for recovery waits for the owner.
        if (next.at.is_some() && next.at == record.last_claimed_at) || record.recovery_needed {
            next.enabled = record.schedule.enabled && next.enabled;
        }
        let changed = next != record.schedule;
        if changed {
            let keep = next.reuse
                && record.schedule.reuse
                && next.provider == record.schedule.provider
                && next.cwd == record.schedule.cwd;
            if !keep {
                record.conversation = None;
            }
            record.schedule = next;
        }
        return Ok((changed, view(record)));
    }
    ensure!(
        state
            .records
            .iter()
            .filter(|record| record.schedule.plugin.as_deref() == Some(plugin))
            .count()
            < MAX_PLUGIN_SCHEDULES,
        "A plugin keeps at most {MAX_PLUGIN_SCHEDULES} schedules"
    );
    // The plugin decides when: a one-off already due runs at the next tick.
    state.records.push(Record {
        last_claimed_at: None,
        schedule,
        created_minute: now.div_euclid(60),
        last_claimed_minute: None,
        last_outcome: None,
        recovery_needed: false,
        conversation: None,
        target: None,
    });
    Ok((true, view(state.records.last().expect("pushed"))))
}

/// A supervised plugin removes one of its schedules (`schedule_remove`):
/// whether it was there.
pub fn plugin_remove(agents: &dyn Agents, plugin: &str, id: &str) -> Result<bool> {
    let paths = Paths::new()?;
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    let before = state.records.clone();
    let removed = plugin_remove_in(&mut state, plugin, id)?;
    if removed {
        store(agents, &paths, &before, &mut state)?;
    }
    Ok(removed)
}

pub(crate) fn plugin_remove_in(state: &mut State, plugin: &str, id: &str) -> Result<bool> {
    ensure!(
        id.strip_prefix(plugin)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|rest| !rest.is_empty()),
        "A plugin's schedule id begins with {plugin}-"
    );
    if let Some(record) = state.records.iter().find(|r| r.schedule.id == id) {
        ensure!(
            record.schedule.plugin.as_deref() == Some(plugin),
            "schedule_taken: {id} is another's schedule"
        );
    }
    let before = state.records.len();
    state.records.retain(|record| record.schedule.id != id);
    Ok(before != state.records.len())
}

/// Whether a one-time schedule is consumed and has nothing left to reconcile.
pub(crate) fn prunable(record: &Record) -> bool {
    record.schedule.at.is_some()
        && record.schedule.at == record.last_claimed_at
        && !record.recovery_needed
        && record.schedule.plugin.is_none()
}

/// Remove all but the newest `keep` completed one-time schedules.
pub(crate) fn prune_finished(state: &mut State, keep: usize) -> bool {
    let mut finished: Vec<(chrono::DateTime<Utc>, String)> = state
        .records
        .iter()
        .filter(|record| prunable(record))
        .filter_map(|record| {
            let at = parse_at(record.schedule.at.as_deref()?).ok()?;
            Some((at, record.schedule.id.clone()))
        })
        .collect();
    if finished.len() <= keep {
        return false;
    }
    finished.sort_by(|a, b| b.cmp(a));
    let removed: std::collections::HashSet<_> = finished
        .split_off(keep)
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    for record in &state.records {
        if record.schedule.source.is_some() && removed.contains(&record.schedule.id) {
            state.retired.push(record.schedule.id.clone());
        }
    }
    state
        .records
        .retain(|record| !removed.contains(&record.schedule.id));
    true
}

pub(crate) fn prune(agents: &dyn Agents, paths: &Paths, keep: usize) -> Result<()> {
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    let before = state.records.clone();
    // With a coordinator, each worker prunes what it runs.
    let me = agents.coordinated();
    let others: Vec<Record> = state
        .records
        .iter()
        .filter(|record| !fires_here(me.as_deref(), record))
        .cloned()
        .collect();
    state
        .records
        .retain(|record| fires_here(me.as_deref(), record));
    let mut changed = prune_finished(&mut state, keep);
    state.records.extend(others);
    // The history keeps a deletion for a week; forgetting a deleted
    // conversation here keeps it forgotten for good.
    for record in &mut state.records {
        if !fires_here(me.as_deref(), record) {
            continue;
        }
        if let Some(conversation) = &record.conversation
            && agents.conversation_deleted(&conversation.provider, &conversation.session_id)?
        {
            record.conversation = None;
            changed = true;
        }
    }
    if changed {
        // While the coordinator is down this waits for the next pass.
        if let Err(error) = store(agents, paths, &before, &mut state) {
            eprintln!("Schedule cleanup waits: {error:#}");
        }
    }
    Ok(())
}
