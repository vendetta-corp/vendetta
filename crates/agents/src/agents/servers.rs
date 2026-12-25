//! Which background shells of an agent serve, for a harness that names their
//! commands and leaves the judging to the worker: Claude's helper's rule
//! ([`vendetta_harness::serving`]), on the scans the worker makes anyway, so
//! nothing is read while nothing runs in the background. The verdicts are kept
//! in `background-servers.json`: to the next worker a server is one at once,
//! never work that ends a second time. A shell's id may be made of its
//! command (omp's are), so the file holds only its hash.

use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_harness::{
    serving::{self, Judge},
    status::{Background, BackgroundKind, HookRecord},
};
use vendetta_protocol::history::Entry;

const FILE: &str = "background-servers.json";
const MAX_BYTES: u64 = 1024 * 1024;
/// How often one shell is read, however many listings ask.
const EVERY: Duration = Duration::from_secs(1);

/// A background shell: its agent's pid, start, and conversation, and its id's hash.
type Shell = (u32, String, String, String);

/// `id` as kept: salted with its conversation, and never the id itself.
fn hashed(session: &str, id: &str) -> String {
    let digest = Sha256::new()
        .chain_update(session)
        .chain_update([0])
        .chain_update(id);
    format!("{:x}", digest.finalize())
}

#[derive(Default)]
struct Judged {
    shells: HashMap<Shell, (Judge, Option<Instant>)>,
    /// The servers as the file names them.
    saved: BTreeSet<Shell>,
}

impl Judged {
    fn load(dir: &Path) -> Self {
        let saved: BTreeSet<Shell> =
            vendetta_protocol_rt::load_json(&dir.join(FILE), MAX_BYTES).unwrap_or_default();
        let shells = saved
            .iter()
            .map(|shell| (shell.clone(), (Judge::server(), None)));
        Self {
            shells: shells.collect(),
            saved,
        }
    }

    fn judge(&mut self, record: &mut HookRecord, now: Instant) {
        let (pid, start, session) = (record.pid, &record.process_start, &record.session_id);
        let key = |id: &str| (pid, start.clone(), session.clone(), hashed(session, id));
        // A shell no longer running is forgotten.
        let background: Vec<String> = record
            .background
            .iter()
            .map(|work| hashed(session, &work.id))
            .collect();
        self.shells.retain(|(of, began, shown, id), _| {
            (*of, began.as_str(), shown.as_str()) != (pid, start, session)
                || background.contains(id)
        });
        for work in record.background.iter_mut().filter(|work| judged(work)) {
            let (judge, read) = self.shells.entry(key(&work.id)).or_default();
            if read.is_none_or(|at| now.duration_since(at) >= EVERY) {
                *read = Some(now);
                judge.read(&serving::commands_listeners(&work.commands), now);
            }
            work.serving = judge.serving();
        }
    }

    /// Forgets the shells of agents that exited.
    fn prune(&mut self) {
        self.shells
            .retain(|(pid, start, ..), _| !super::history::process_exited(*pid, start));
    }

    /// Writes the servers when they changed.
    fn save(&mut self, dir: &Path) {
        if self.servers() == self.saved {
            return;
        }
        self.saved = self.servers();
        let written = serde_json::to_vec(&self.saved)
            .map_err(anyhow::Error::from)
            .and_then(|raw| vendetta_protocol_rt::write_private(&dir.join(FILE), &raw));
        if let Err(error) = written {
            eprintln!("Background servers not kept: {error:#}");
        }
    }

    fn servers(&self) -> BTreeSet<Shell> {
        let serving = self.shells.iter().filter(|(_, (judge, _))| judge.serving());
        serving.map(|(shell, _)| shell.clone()).collect()
    }
}

/// Whether the worker judges `work`: a shell whose harness names its commands
/// and does not say itself that it serves.
fn judged(work: &Background) -> bool {
    work.kind == BackgroundKind::Shell && !work.serving && !work.commands.is_empty()
}

vendetta_instance::instance_local! {
    static JUDGED: Mutex<Option<Judged>> = Mutex::new(None);
}

/// Marks the background shells of `record` that serve.
pub(super) fn judge(record: &mut HookRecord) {
    let dir = vendetta_protocol_rt::state_directory();
    let mut known = JUDGED.lock().unwrap_or_else(|poison| poison.into_inner());
    if known.is_none() && !record.background.iter().any(judged) {
        return;
    }
    let known = known.get_or_insert_with(|| Judged::load(&dir));
    known.judge(record, Instant::now());
    // Only the worker keeps them; a command that lists agents reads them.
    if vendetta_base::in_worker() {
        known.save(&dir);
    }
}

/// After a listing of the agents' records: an exited agent left none, so its
/// shells are forgotten here. Nothing is asked while none was judged.
pub(super) fn listed() {
    if !vendetta_base::in_worker() {
        return;
    }
    let mut known = JUDGED.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(known) = known.as_mut() {
        known.prune();
        known.save(&vendetta_protocol_rt::state_directory());
    }
}

/// How much of what the turn `entry` ended left in the background keeps its
/// agent working: all but the servers, as last judged.
pub fn work_left(entry: &Entry) -> usize {
    let known = JUDGED.lock().unwrap_or_else(|poison| poison.into_inner());
    let serves = |id: &str| {
        known.as_ref().is_some_and(|known| {
            let (start, session) = (entry.process_start.clone(), entry.session_id.clone());
            let shell = (entry.pid, start, session, hashed(&entry.session_id, id));
            let judge = known.shells.get(&shell);
            judge.is_some_and(|(judge, _)| judge.serving())
        })
    };
    let work = entry.background.iter();
    work.filter(|work| work["serving"] != true && !work["id"].as_str().is_some_and(serves))
        .count()
}

#[cfg(test)]
mod tests;
