//! The worker's side of a harness's native bridge
//! (`vendetta_harness::native`): which helper it trusts, and the native
//! records it reads.

use crate::agents::discovery::{State, process_start};
use crate::agents::harness::detect;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::Duration,
};
use vendetta_base::harnesses as registry;
use vendetta_harness::native::{self, NativeRecord};
use vendetta_harness::status::HookRecord;

/// A native record older than this, its helper has stopped reporting.
const FRESH: Duration = Duration::from_secs(5);

/// The program a harness's native helper runs: its harness plugin's binary,
/// installed beside this one.
pub(crate) fn helper_program(id: &str) -> Result<std::path::PathBuf> {
    vendetta_plugins::sibling(&format!("vendetta-harness-{id}"))
}

/// The installed path of a running executable: reinstalling replaces the
/// binary at the same path, and a helper started before runs the replaced
/// inode, whose link names that path with " (deleted)".
fn installation(link: &Path) -> &Path {
    link.to_str()
        .and_then(|link| link.strip_suffix(" (deleted)"))
        .map_or(link, Path::new)
}

/// Helper `helper` serves harness `id`'s root `root`, started at `start`:
/// its exact direct child, or of one without a terminal the keeper holding the pipe it reads;
/// this user's, running that harness's helper program. Descendants and other installed copies are not trusted.
pub fn verify_helper(id: &str, helper: u32, root: u32, start: &str) -> Result<()> {
    verify_root(id, root, start)?;
    let helper_start = process_start(helper);
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    match native::kept_input(root) {
        Some(input) => native::verify_keeper(helper, &input)?,
        None => native::verify_child(helper, root)?,
    }
    let program =
        vendetta_protocol_rt::process::executable(helper).context("Missing helper executable")?;
    ensure!(
        installation(&program) == helper_program(id)?,
        "Helper executable mismatch"
    );
    ensure!(
        process_start(helper) == helper_start,
        "Helper lifetime changed"
    );
    Ok(())
}

/// Root `root`, started at `start`, runs harness `id` with a bridge of ours: its Mod, or its keeper.
fn verify_root(id: &str, root: u32, start: &str) -> Result<()> {
    native::verify_root(root, start, |name, args| {
        detect::agent(name, args, root).is_some_and(|harness| {
            harness.id().as_str() == id
                && (harness.capabilities.has_mod || detect::kept(name, root).is_some())
        })
    })
}

/// Whether the native record at `path` is fresh: `None` for a path that is
/// none, `Some(false)` for one whose helper is gone or stopped reporting.
/// Native records remain after their helper ends, so an observer's Stop
/// cannot bring back Idle; only the state a helper an upgrade replaced left
/// stands, as fresh as ever, until its root's next helper reports.
pub(crate) fn record_fresh(path: &Path, hook: &HookRecord) -> Option<bool> {
    let name = path.file_name()?.to_str()?;
    // Named for the harness whose helper keeps it.
    let (id, _) = name.split_once("-native-")?;
    let its = registry::capabilities(id);
    if !its.has_mod && !(its.headless && hook.headless) {
        return None;
    }
    let valid = || -> Result<()> {
        ensure!(hook.provider == id, "Invalid native provider");
        let prefix = native::record_prefix(id, hook.pid, &hook.process_start);
        let suffix = name
            .strip_prefix(&prefix)
            .and_then(|suffix| suffix.strip_suffix(".json"))
            .context("Invalid native filename")?;
        let (helper, helper_start) = suffix.split_once('-').context("Missing helper lifetime")?;
        let helper: u32 = helper.parse()?;
        ensure!(!helper_start.is_empty(), "Missing helper lifetime");
        let runs = || process_start(helper) == helper_start;
        let verified = verify_helper(id, helper, hook.pid, &hook.process_start);
        if !(verified.is_ok() && runs()) {
            // One that ends keeps its start until its root reaps it, but no
            // program; one that runs and is no helper of the root is refused.
            ensure!(
                !runs() || vendetta_protocol_rt::process::executable(helper).is_none(),
                "Not the root's helper"
            );
            // Replaced, it writes its last record as it ends, so `hook` may be
            // the one before.
            let now = chrono::Utc::now().timestamp_millis();
            ensure!(
                NativeRecord::read(path).is_some_and(|record| {
                    record.hook.heartbeat_ms >= hook.heartbeat_ms && record.handing_over(now)
                }),
                "Stale helper lifetime"
            );
            verify_root(id, hook.pid, &hook.process_start)?;
        }
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file()
                && meta.uid() == vendetta_protocol_rt::process::uid()
                && meta.permissions().mode() & 0o777 == 0o600,
            "Unsafe native marker"
        );
        ensure!(native::is_detail(id, &hook.detail), "Invalid native detail");
        let age = chrono::Utc::now()
            .timestamp_millis()
            .checked_sub(hook.heartbeat_ms)
            .context("Invalid native timestamp")?;
        ensure!(
            (0..=FRESH.as_millis() as i64).contains(&age),
            "Stale native marker"
        );
        Ok(())
    };
    Some(valid().is_ok())
}

/// The lines native helpers added to [`native::FAILURES`] since the last
/// call, said in the worker's log; none the first time, which only marks
/// where the file ends.
pub(crate) fn forward_failures() {
    vendetta_instance::instance_local! {
        static READ: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);
    }
    let path = vendetta_protocol_rt::state_directory().join(native::FAILURES);
    let mut read = READ.lock().unwrap();
    for line in new_failures(&path, &mut read) {
        eprintln!("Native helper failed: {line}");
    }
}

/// The whole lines `path` holds past `read`, which then marks its end; a
/// file that shrank, as one that started over, is read from its start.
fn new_failures(path: &Path, read: &mut Option<u64>) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let length = fs::metadata(path).map_or(0, |meta| meta.len());
    let Some(from) = *read else {
        *read = Some(length);
        return Vec::new();
    };
    let from = if length < from { 0 } else { from };
    if length == from {
        *read = Some(length);
        return Vec::new();
    }
    let mut text = String::new();
    let opened = fs::File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::Start(from))?;
        file.take(64 * 1024).read_to_string(&mut text)
    });
    if opened.is_err() {
        return Vec::new();
    }
    // Only whole lines: a line being written is read next time.
    let whole = text.rfind('\n').map_or(0, |end| end + 1);
    *read = Some(from + whole as u64);
    text[..whole].lines().map(str::to_owned).collect()
}

/// What a root's helper last knew once every native record of it has gone
/// stale.
pub struct Stale {
    pub session_id: String,
    pub state: State,
    pub question: bool,
}

/// The last known state of harness `id`'s root `root`, started at `start`,
/// when none of its native records is fresh; `None` while one is, or none
/// knows a state.
pub fn stale(id: &str, root: u32, start: &str) -> Option<Stale> {
    stale_in(&vendetta_protocol_rt::records_directory(), id, root, start)
}

pub(super) fn stale_in(dir: &Path, id: &str, root: u32, start: &str) -> Option<Stale> {
    let mut newest: Option<NativeRecord> = None;
    for (path, _) in native::earlier_records(dir, id, root, start, Path::new("")) {
        let Some(record) = fs::symlink_metadata(&path)
            .ok()
            .filter(|meta| meta.is_file() && meta.len() <= 64 * 1024)
            .and_then(|_| fs::read(&path).ok())
            .and_then(|raw| serde_json::from_slice::<NativeRecord>(&raw).ok())
        else {
            continue;
        };
        let hook = &record.hook;
        if hook.provider != id || hook.pid != root || hook.process_start != start {
            continue;
        }
        if record_fresh(&path, hook) != Some(false) {
            return None;
        }
        if newest
            .as_ref()
            .is_none_or(|newest| hook.heartbeat_ms > newest.hook.heartbeat_ms)
        {
            newest = Some(record);
        }
    }
    let record = newest?;
    let known = match record.hook.state {
        // As shown too: work it last named, or a shell, may still run.
        State::Unknown => {
            let known = record.known?;
            native::Known {
                state: vendetta_harness::status::shown_state(
                    known.state,
                    known.question,
                    "",
                    &record.hook.background,
                ),
                ..known
            }
        }
        _ => {
            // As shown: background work keeps an ended turn running.
            let shown = record.hook.clone().background_shown();
            native::Known {
                state: shown.state,
                question: shown.question_pending.unwrap_or(false),
            }
        }
    };
    Some(Stale {
        session_id: record.hook.session_id,
        state: known.state,
        question: known.question,
    })
}

/// The background work the native records of harness `id`'s root `root`, started
/// at `start`, name as running, by its ids, whatever their state reads; `None`
/// while a shell runs, whose end its harness need not record.
pub fn work_named(id: &str, root: u32, start: &str) -> Option<Vec<String>> {
    work_in(&vendetta_protocol_rt::records_directory(), id, root, start)
}

fn work_in(dir: &Path, id: &str, root: u32, start: &str) -> Option<Vec<String>> {
    use vendetta_harness::status::BackgroundKind;
    let mut ids = Vec::new();
    for work in native::earlier_records(dir, id, root, start, Path::new(""))
        .iter()
        .filter_map(|(path, _)| fs::read(path).ok())
        .filter_map(|raw| serde_json::from_slice::<NativeRecord>(&raw).ok())
        .filter(|record| record.hook.process_start == start)
        .flat_map(|record| record.hook.background)
        .filter(|work| !work.serving)
    {
        if work.kind == BackgroundKind::Shell {
            return None;
        }
        if !ids.contains(&work.id) {
            ids.push(work.id);
        }
    }
    Some(ids)
}

/// Whether the helper of harness `id`'s root `root`, started at `start`, says its
/// session keeps an older Mod than is installed.
pub fn outdated(id: &str, root: u32, start: &str) -> bool {
    outdated_in(&vendetta_protocol_rt::records_directory(), id, root, start)
}

fn outdated_in(dir: &Path, id: &str, root: u32, start: &str) -> bool {
    native::earlier_records(dir, id, root, start, Path::new(""))
        .iter()
        .filter(|(_, gone)| !gone)
        .filter_map(|(path, _)| NativeRecord::read(path))
        .any(|record| record.outdated)
}

#[cfg(test)]
mod tests;
