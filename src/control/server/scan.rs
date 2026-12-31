//! Control socket event publisher loop, status/transcript/directory
//! watchers, agent discovery scans, and transcript resolution.

use super::hub::{Hub, fire_alerts};
use crate::control::methods::Control;

use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::handle::Listing;
use vendetta_agents::terminals::terminal::Terminals;
use vendetta_harness::status::BackgroundKind;
use vendetta_protocol::Event;

/// Files are stat'ed every tick, and as soon as a live agent's transcript or
/// a status record is written (see [`vendetta_base::file_wake`]), at most once
/// per [`WAKE_GAP`]. Native helpers rewrite their records several times a
/// second as heartbeats, so a record's wake reads only the records written,
/// and a heartbeat alone goes no further. Agent discovery queries tmux and
/// walks /proc, so it runs on a slower cadence, or at once when what a status
/// record says changes.
pub(super) const FILE_TICK: Duration = Duration::from_millis(250);
/// The shortest pass a write wakes: writes within it are seen together.
pub(super) const WAKE_GAP: Duration = Duration::from_millis(50);
/// How long a changed status record waits for others written with it, so
/// agents changing together are one scan, not one per pass they straddle.
pub(super) const STATUS_SETTLE: Duration = Duration::from_millis(20);
/// How often agents are discovered when no changed status record, name,
/// team, or project file asks sooner. Each scan walks `/proc`: at 1 s that
/// was about 40% of the idle worker's CPU.
pub(super) const AGENT_SCAN: Duration = Duration::from_secs(2);

/// How often agents are discovered: [`AGENT_SCAN`], shortened or lengthened
/// for an owned test worker by `VENDETTA_TEST_AGENT_SCAN_MS`.
pub(crate) fn agent_scan() -> Duration {
    vendetta_instance::instance_local! {
        static SCAN: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    }
    *SCAN.get_or_init(|| vendetta_protocol::timer("AGENT_SCAN", AGENT_SCAN))
}
/// Transcript lookups walk provider directories; retry misses slowly.
pub(super) const RESOLVE_RETRY: Duration = Duration::from_secs(10);
/// A running agent's missing transcript is looked up sooner: its turn is
/// writing one, and each reply in it waits on the lookup.
pub(super) const RESOLVE_RUNNING: Duration = Duration::from_secs(1);

vendetta_instance::instance_local! {
    /// When a read of an agent's transcript gives a reply it holds back now
    /// (Unix ms), by process key: nothing written tells of it.
    static HELD: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());
}

/// A read of `process_key`'s transcript held a reply back until `until_ms`:
/// the transcript is reported as changed then, once, or before by a write.
pub(crate) fn held_until(process_key: &str, until_ms: i64) {
    HELD.lock()
        .unwrap()
        .insert(process_key.to_owned(), until_ms);
}

/// A `transcript` event for each agent whose held reply a read now gives.
pub(crate) fn held_events(now_ms: i64) -> Vec<Event> {
    HELD.lock()
        .unwrap()
        .extract_if(.., |_, until_ms| *until_ms <= now_ms)
        .map(|(process_key, _)| Event::Transcript { process_key })
        .collect()
}

/// What the publisher last observed for one agent's transcript.
pub(super) struct Transcript {
    pub(super) session_id: String,
    pub(super) provider: String,
    pub(super) path: Option<PathBuf>,
    pub(super) resolved: Instant,
    /// The agent's state at the last lookup: a turn starting may have made
    /// the transcript a lookup missed.
    pub(super) state: String,
    pub(super) stamp: Option<(u64, u64, i64, i64)>,
    /// The file last looked at, and when; none for a link, whose file is written elsewhere.
    pub(super) looked: Option<(PathBuf, Instant)>,
}

impl Transcript {
    /// Whether its file is as last looked at: nothing was written in its folder, one of `quiet`.
    /// Past [`BACKSTOP`](vendetta_base::file_wake::BACKSTOP) it is looked at all the same.
    fn unwritten(&self, quiet: &HashSet<PathBuf>) -> bool {
        (self.looked.as_ref()).is_some_and(|(path, at)| {
            self.path.as_ref() == Some(path)
                && at.elapsed() < vendetta_base::file_wake::BACKSTOP
                && path.parent().is_some_and(|folder| quiet.contains(folder))
        })
    }
}

#[derive(Default)]
pub(super) struct Observed {
    pub(super) agents: Option<u64>,
    /// This worker's own agents as last scanned: a change is its Agents event.
    pub(super) own_agents: Option<u64>,
    /// Fingerprints of own agents for conversations currently waiting to leave this computer.
    pub(super) leaving_agents: HashMap<String, u64>,
    pub(super) listing: Option<Listing>,
    /// The other workers' agents as the scan last read them through the
    /// coordinator: none until read, or after their change.
    pub(super) fleet_agents: Option<Vec<Value>>,
    pub(super) transcripts: HashMap<String, Transcript>,
    /// The transcripts' folders nothing was written in since the last pass.
    pub(super) quiet: HashSet<PathBuf>,
    /// Those a transcript changed in all the same: the watched one was moved away.
    pub(super) moved: HashSet<PathBuf>,
    pub(super) history: Option<u64>,
    pub(super) history_changes: vendetta_base::file_wake::Changes,
    pub(super) deletions: Option<u64>,
    pub(super) deletion_changes: vendetta_base::file_wake::Changes,
    pub(super) statuses: Option<u64>,
    pub(super) status_records: Read,
    pub(super) names: Option<u64>,
    pub(super) teams: Option<u64>,
    pub(super) mutes: Option<u64>,
    pub(super) order: Option<u64>,
    pub(super) pins: Option<u64>,
    pub(super) kept: Option<u64>,
    pub(super) projects: Option<u64>,
    pub(super) config: Option<u64>,
    pub(super) schedules: Option<u64>,
    pub(super) scanned: Option<Instant>,
}

impl Observed {
    /// What wakes the loop when written: the folders of the live agents'
    /// transcripts, and the status records'. Nothing while nobody listens.
    pub(super) fn watched(&self) -> HashSet<PathBuf> {
        self.transcripts
            .values()
            .filter_map(|transcript| transcript.path.as_deref()?.parent())
            .map(Path::to_path_buf)
            .chain(
                self.statuses
                    .is_some()
                    .then(vendetta_agents::agents::hooks::directories)
                    .into_iter()
                    .flatten(),
            )
            .collect()
    }
}

/// Follows each sent prompt until it lands, a tick at a time while one is under way, and says when
/// one is added or withdrawn: a host linked to this worker in a sandbox reads
/// them again.
pub(super) fn fates_loop(hub: &Mutex<Hub>, stop: &AtomicBool) {
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("Prompt fates", Duration::from_secs(120));
    let mut added = 0;
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        let prompts = hub.lock().unwrap().prompts.clone();
        let now = prompts.lock().unwrap().revision();
        if vendetta_agents::agents::prompts::refresh(&prompts) || now != added {
            hub.lock().unwrap().publish(&Event::Prompts);
        }
        added = now;
        vendetta_agents::agents::prompts::save(&prompts);
        vendetta_agents::agents::switches::refresh();
        vendetta_agents::agents::prompts::until_stirred(&prompts, FILE_TICK);
    }
}

pub(super) fn publish_loop(tmux_socket: &Path, hub: &Mutex<Hub>, stop: &AtomicBool) {
    vendetta_agents::agents::harness_link::forbid_calls_on_this_thread();
    let mut control = None;
    let mut observed = Observed::default();
    let mut wake = vendetta_base::file_wake::Wake::new();
    let records = vendetta_agents::agents::hooks::directories();
    for directory in &records {
        wake.records(directory);
    }
    // The records folders were listed by a pass that began with them watched.
    let mut listed_watched = false;
    // The last pass that looked at everything; one a transcript write wakes
    // between ticks looks at transcripts alone.
    let mut swept: Option<Instant> = None;
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Control socket scan", Duration::from_secs(120));
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        let started = Instant::now();
        let full = swept
            .is_none_or(|at| started.duration_since(at) + Duration::from_millis(5) >= FILE_TICK);
        if full {
            swept = Some(started);
            fire_alerts(hub);
            for event in held_events(chrono::Utc::now().timestamp_millis()) {
                hub.lock().unwrap().publish(&event);
            }
        }
        if hub.lock().unwrap().active() {
            if control.is_none() {
                let scans = hub.lock().unwrap().scans.clone();
                control =
                    vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_path_buf()))
                        .ok()
                        .map(|host| (Control::new(host.clone()).publishing_scans(scans), host));
            }
            if let Some((control, host)) = control.as_mut() {
                if std::mem::take(&mut hub.lock().unwrap().fleet_agents) {
                    observed.fleet_agents = None;
                }
                let written = wake.written();
                observed.quiet = wake.quiet();
                // What the folders' wake names is all that changed there once
                // they were listed while watched, unless it lost events.
                let watching = records.iter().all(|directory| wake.watching(directory));
                let known = listed_watched && watching && !written.lost;
                let events = if full {
                    // Listed now unless known, and watched since this pass began.
                    listed_watched = watching;
                    scan(
                        control,
                        host.as_ref(),
                        &mut observed,
                        known.then_some(&written),
                    )
                } else if written.lost {
                    status_events(control, host.as_ref(), &mut observed, None)
                } else if !written.is_empty() {
                    status_events(control, host.as_ref(), &mut observed, Some(&written))
                } else {
                    transcript_events(&mut observed)
                };
                for event in events {
                    hub.lock().unwrap().publish(&event);
                }
                if let Some(listing) = observed.listing.take() {
                    hub.lock().unwrap().deliver(&listing);
                }
            }
        } else {
            // Nobody listens: a later subscriber starts from a full read.
            let _ = wake.written();
            listed_watched = false;
            observed = Observed::default();
            hub.lock().unwrap().running.clear();
        }
        for folder in observed.moved.drain() {
            wake.forget(&folder);
        }
        wake.watch(&observed.watched());
        let tick = swept.unwrap_or(started) + FILE_TICK;
        wake.sleep(started + WAKE_GAP, tick);
    }
}

fn fingerprint(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The scheduler's state and its record of itself, by inode, size, and
/// modification time.
fn schedules_stamp() -> u64 {
    let directory = vendetta_protocol_rt::state_directory().join("schedules");
    fingerprint(&["state.json", "worker.json"].map(|name| {
        fs::metadata(directory.join(name))
            .ok()
            .map(|meta| (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
    }))
}

/// Hash names, sizes, and modification times of a directory's entries.
fn directory_stamp(path: &Path) -> u64 {
    let mut entries: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((
                entry.file_name(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        })
        .collect();
    entries.sort();
    fingerprint(&entries)
}

fn changed(previous: &mut Option<u64>, current: u64) -> bool {
    previous.replace(current) != Some(current)
}

/// What a status record says that matters, by its file's inode, size, and
/// modification time: a file not rewritten is not read again. None for a
/// JSON file that is not a status record.
pub(super) type Said = Option<(
    vendetta_agents::agents::discovery::State,
    Option<bool>,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    // Its background jobs: each one's id, kind and whether it serves.
    Vec<(String, BackgroundKind, bool)>,
)>;
pub(super) type Stamp = (u64, u64, i64, i64);
/// The records as last read, by path.
pub(super) type Read = BTreeMap<PathBuf, (Stamp, Said)>;

/// Status records without their liveness heartbeats: a change here is an
/// observed agent transition and warrants discovery before the next cadence.
/// Lists every folder of `directories`.
pub(super) fn status_stamp(read: &mut Read, directories: &[PathBuf]) -> u64 {
    let paths: Vec<_> = directories
        .iter()
        .flat_map(|directory| fs::read_dir(directory).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .collect();
    statuses_read(read, paths, true)
}

/// [`status_stamp`] after only `paths` were written, as the records folders'
/// wake names them: the same stamp, without listing a folder.
pub(super) fn status_stamp_of(read: &mut Read, paths: &std::collections::BTreeSet<PathBuf>) -> u64 {
    statuses_read(read, paths.iter().cloned(), false)
}

/// Reads `paths` again where rewritten, forgetting the rest when `all` lists
/// every folder, and stamps what every record says.
pub(super) fn statuses_read(
    read: &mut Read,
    paths: impl IntoIterator<Item = PathBuf>,
    all: bool,
) -> u64 {
    let mut seen = HashSet::new();
    for file in paths {
        if file.extension().is_none_or(|s| s != "json") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&file) else {
            read.remove(&file);
            continue;
        };
        let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
        if all {
            seen.insert(file.clone());
        }
        if read.get(&file).is_some_and(|(known, _)| *known == stamp) {
            continue;
        }
        let said: Said = fs::read(&file)
            .ok()
            .and_then(|raw| {
                serde_json::from_slice::<vendetta_harness::status::HookRecord>(&raw).ok()
            })
            .map(|record| {
                (
                    record.state,
                    record.question_pending,
                    record.session_id,
                    record.detail,
                    record.updated_ms,
                    record.choice_ms,
                    record.compacting_ms,
                    (record.background.into_iter())
                        .map(|job| (job.id, job.kind, job.serving))
                        .collect(),
                )
            });
        read.insert(file, (stamp, said));
    }
    if all {
        read.retain(|file, _| seen.contains(file));
    }
    let entries: Vec<_> = read
        .iter()
        .filter_map(|(file, (_, said))| {
            let said = said.as_ref()?;
            Some((
                file, &said.0, said.1, &said.2, &said.3, said.4, said.5, said.6, &said.7,
            ))
        })
        .collect();
    fingerprint(&entries)
}

/// A `transcript` event for each live agent whose transcript changed. One in a folder nothing was
/// written in is not looked at.
pub(super) fn transcript_events(observed: &mut Observed) -> Vec<Event> {
    let mut events = Vec::new();
    for (key, transcript) in &mut observed.transcripts {
        if transcript.unwritten(&observed.quiet) {
            continue;
        }
        let Some(stamp) = transcript.path.as_ref().and_then(|path| {
            let at = Instant::now();
            let mut metadata = fs::symlink_metadata(path).ok()?;
            transcript.looked = None;
            if metadata.is_symlink() {
                metadata = fs::metadata(path).ok()?;
            } else {
                transcript.looked = Some((path.clone(), at));
            }
            Some((
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        }) else {
            continue;
        };
        if transcript.stamp.replace(stamp) != Some(stamp) {
            // A link's file is written elsewhere.
            let folder = (transcript.looked.as_ref()).and_then(|(path, _)| path.parent());
            observed
                .moved
                .extend(folder.and_then(|folder| observed.quiet.get(folder).cloned()));
            trace(format_args!("{key} changed"));
            // Read again now, which says anew what it still holds back.
            HELD.lock().unwrap().remove(key);
            events.push(Event::Transcript {
                process_key: key.clone(),
            });
        }
    }
    events
}

/// A tick's pass over everything. `written` names the records written since
/// the last pass, when the wake knows them all: the folders are then listed
/// only with each agent scan, never for a heartbeat.
pub(super) fn scan(
    control: &mut Control,
    host: &Terminals,
    observed: &mut Observed,
    written: Option<&vendetta_base::file_wake::Written>,
) -> Vec<Event> {
    let mut events = Vec::new();
    let due = observed
        .scanned
        .is_none_or(|at| at.elapsed() >= agent_scan());
    let stamp = tick_statuses(observed, written, due);
    let statuses = changed(&mut observed.statuses, stamp);
    // A new name retitles live agents and recorded conversations at once.
    let names = changed(
        &mut observed.names,
        fingerprint(&vendetta_agents::agents::names::stamp()),
    );
    // A team change places live agents and recorded conversations at once.
    let teams = changed(
        &mut observed.teams,
        fingerprint(&vendetta_agents::agents::teams::stamp()),
    );
    if teams {
        events.push(Event::Teams);
    }
    // So does muting.
    let mutes = changed(
        &mut observed.mutes,
        fingerprint(&vendetta_agents::agents::mutes::stamp()),
    );
    // Manual agent order, synced across apps.
    let order = changed(
        &mut observed.order,
        fingerprint(&vendetta_agents::agents::order::stamp()),
    );
    if order {
        events.push(Event::Order);
    }
    // And the owner's pins.
    if changed(
        &mut observed.pins,
        fingerprint(&vendetta_agents::agents::pins::stamp()),
    ) {
        events.push(Event::Pins);
    }
    // And keeping, or making ephemeral.
    let kept = changed(
        &mut observed.kept,
        fingerprint(&(
            vendetta_agents::agents::kept::stamp(),
            vendetta_agents::agents::kept::EPHEMERAL.stamp(),
        )),
    );
    // And a project file's agents.
    let projects = changed(
        &mut observed.projects,
        vendetta_agents::agents::bindings::generation(),
    );
    if projects {
        events.push(Event::ProjectFiles);
    }
    // The scheduler's records and runs, rewritten as they change, and its
    // record of itself, written as it starts.
    if changed(&mut observed.schedules, schedules_stamp()) {
        events.push(Event::Schedules);
    }
    // A changed `[auto_delete]` dates exited conversations anew.
    let config = changed(
        &mut observed.config,
        fingerprint(&vendetta_agents::agents::auto_delete::stamp().ok()),
    );
    // What changes a listing makes every scan before it stale for reads.
    if statuses || names || teams || mutes || kept || projects {
        crate::control::methods::invalidate_scans();
    }
    if statuses {
        settle_statuses(observed);
    }
    if statuses || names || teams || mutes || kept || projects || due {
        // A changed status record alone, between scans: its process is read
        // afresh, the rest of `/proc` as the last scan found it.
        let status_only = statuses && !(names || teams || mutes || kept || projects || due);
        control.reuse_process_table(status_only.then(agent_scan));
        if !status_only {
            observed.scanned = Some(Instant::now());
        }
        scan_agents(control, host, observed, &mut events);
        control.reuse_process_table(None);
    }
    resolve_pending(observed);
    events.extend(transcript_events(observed));
    // Hundreds of journals: listed again only after a change in the folder.
    if (observed
        .history_changes
        .maybe(&vendetta_agents::agents::history::directory())
        && changed(
            &mut observed.history,
            directory_stamp(&vendetta_agents::agents::history::directory()),
        ))
        || names
        || teams
        || mutes
        || kept
        || projects
        || config
    {
        events.push(Event::History);
    }
    let lifecycle = vendetta_agents::agents::lifecycle::directory().join("lifecycle");
    if observed.deletion_changes.maybe(&lifecycle)
        && changed(&mut observed.deletions, directory_stamp(&lifecycle))
    {
        events.push(Event::Deletions);
    }
    events
}

/// The status stamp a tick takes: from the records `written` alone between
/// agent scans, once a stamp was taken; else listing every records folder.
pub(super) fn tick_statuses(
    observed: &mut Observed,
    written: Option<&vendetta_base::file_wake::Written>,
    due: bool,
) -> u64 {
    let stamped = observed.statuses.is_some();
    match written {
        Some(written) if stamped && !due => {
            status_stamp_of(&mut observed.status_records, &written.paths)
        }
        _ => status_stamp(
            &mut observed.status_records,
            &vendetta_agents::agents::hooks::directories(),
        ),
    }
}

/// Waits for records written with a changed one, so agents changing
/// together are one scan, and stamps them all.
pub(super) fn settle_statuses(observed: &mut Observed) {
    thread::sleep(STATUS_SETTLE);
    observed.statuses = Some(status_stamp(
        &mut observed.status_records,
        &vendetta_agents::agents::hooks::directories(),
    ));
}

/// A pass status records' writes wake between ticks: a heartbeat alone reads
/// the records written (`None`: lost, all of them) and stops there; a change
/// in what one says reads its agent again at once, as the next tick would.
pub(super) fn status_events(
    control: &mut Control,
    host: &Terminals,
    observed: &mut Observed,
    written: Option<&vendetta_base::file_wake::Written>,
) -> Vec<Event> {
    let mut events = Vec::new();
    let stamp = match written {
        Some(written) => status_stamp_of(&mut observed.status_records, &written.paths),
        None => status_stamp(
            &mut observed.status_records,
            &vendetta_agents::agents::hooks::directories(),
        ),
    };
    if changed(&mut observed.statuses, stamp) {
        crate::control::methods::invalidate_scans();
        settle_statuses(observed);
        control.reuse_process_table(Some(agent_scan()));
        scan_agents(control, host, observed, &mut events);
        control.reuse_process_table(None);
        resolve_pending(observed);
    }
    events.extend(transcript_events(observed));
    events
}

/// A listed agent as `agent_started` tells of it, when its process is this
/// sandbox's and still the one listed.
pub(super) fn agent_lifecycle(agent: &Value) -> Option<vendetta_protocol::AgentLifecycle> {
    let process_key = agent["process_key"].as_str()?;
    let (_, provider, pid, start) = vendetta_protocol::process_identity(process_key)?;
    if start.is_empty() || vendetta_protocol_rt::process::process_start(pid) != start {
        return None;
    }
    let text = |key: &str| agent[key].as_str().unwrap_or_default().to_owned();
    let shown = !text("pane").is_empty();
    Some(vendetta_protocol::AgentLifecycle {
        pid,
        start_time: start.to_owned(),
        process_key: process_key.to_owned(),
        conversation_key: text("conversation_key"),
        provider: provider.to_owned(),
        cwd: text("cwd"),
        project: text("project"),
        terminal: if shown {
            text("server_key")
        } else {
            String::new()
        },
    })
}

/// `agents` as observable state, in one order: handles are per connection.
pub(super) fn without_handles(agents: &[Value]) -> Vec<Value> {
    let mut agents = agents.to_vec();
    for agent in &mut agents {
        if let Some(agent) = agent.as_object_mut() {
            agent.remove("id");
        }
    }
    agents.sort_by_key(|agent| agent["process_key"].as_str().unwrap_or("").to_owned());
    agents
}

pub(super) fn scan_agents(
    control: &mut Control,
    host: &Terminals,
    observed: &mut Observed,
    events: &mut Vec<Event>,
) {
    // This worker's own agents afresh; the fleet's, read through the
    // coordinator, only after another worker's Agents event: a status
    // record written here changes none of theirs.
    let start = super::start_now();
    let found = host.backends();
    let mut kinds = vendetta_agents::agents::terminal::plugin_kinds().into_iter();
    let complete = !vendetta_agents::agents::harness_plugins::undeclared()
        && kinds.all(|kind| found.iter().any(|terminal| terminal.kind() == kind));
    let Ok(listing) = control.call_inner("list_agents", json!({})) else {
        return;
    };
    if complete {
        super::listed(start);
    }
    let mut agents: Vec<Value> = listing["agents"].as_array().cloned().unwrap_or_default();
    // Typed terminal input resets inactivity without touching a transcript.
    let revisions = host.input_revisions();
    // Its own change is this worker's Agents event, which its fleet hears;
    // another worker's change reached them as that worker's own.
    let own_agents = without_handles(&agents);
    let own = fingerprint(&(
        serde_json::to_string(&own_agents).unwrap_or_default(),
        &revisions,
    ));
    if changed(&mut observed.own_agents, own) {
        vendetta_agents::agents::message_log::listed(&own_agents);
        let leaving = vendetta_agents::agents::homes::leaving();
        if leaving.is_empty() {
            observed.leaving_agents.clear();
        } else {
            let mut woke = false;
            let mut current = HashMap::with_capacity(leaving.len());
            for home in &leaving {
                let relevant: Vec<Value> = own_agents
                    .iter()
                    .filter(|agent| {
                        agent["conversation_key"].as_str() == Some(home.conversation.as_str())
                    })
                    .map(|agent| {
                        json!([
                            &agent["process_key"],
                            &agent["session_id"],
                            &agent["state"],
                            &agent["question_pending"],
                            &agent["background"],
                            &agent["compacting_ms"],
                        ])
                    })
                    .collect();
                let fp = fingerprint(&serde_json::to_string(&relevant).unwrap_or_default());
                if observed.leaving_agents.get(&home.conversation) != Some(&fp) {
                    woke = true;
                }
                current.insert(home.conversation.clone(), fp);
            }
            observed.leaving_agents = current;
            if woke {
                vendetta_agents::agents::homes::agent_changed();
            }
        }
        events.push(Event::Agents);
    }
    if observed.fleet_agents.is_none() {
        use crate::control::methods::{ListPart, ListReading};
        observed.fleet_agents = control.list_part(ListReading::Agents, ListPart::Fleet).ok();
    }
    let has_fleet = observed
        .fleet_agents
        .as_ref()
        .is_some_and(|fleet| !fleet.is_empty());
    let (agents, all_hash) = if has_fleet {
        agents.extend(observed.fleet_agents.iter().flatten().cloned());
        let agents = without_handles(&agents);
        let hash = fingerprint(&(
            serde_json::to_string(&agents).unwrap_or_default(),
            &revisions,
        ));
        (agents, hash)
    } else {
        (own_agents, own)
    };
    if changed(&mut observed.agents, all_hash) {
        observed.listing = Some(Arc::new(agents.clone()));
    }
    let live: HashSet<_> = agents
        .iter()
        .filter_map(|agent| agent["process_key"].as_str())
        .collect();
    observed.transcripts.retain(|key, _| {
        let keep = live.contains(key.as_str());
        if !keep {
            trace(format_args!("{key} dropped: not listed"));
        }
        keep
    });
    for agent in &agents {
        let (Some(key), Some(provider), Some(session_id)) = (
            agent["process_key"].as_str(),
            agent["provider"].as_str(),
            agent["session_id"].as_str(),
        ) else {
            continue;
        };
        let Some(provider) = vendetta_base::harnesses::id_of(provider).filter(|provider| {
            vendetta_agents::agents::harness::capabilities(provider).transcripts
        }) else {
            continue;
        };
        if session_id.is_empty() {
            continue;
        }
        let transcript = observed
            .transcripts
            .entry(key.to_owned())
            .or_insert_with(|| Transcript {
                session_id: String::new(),
                provider: provider.to_owned(),
                path: None,
                resolved: Instant::now(),
                state: String::new(),
                stamp: None,
                looked: None,
            });
        let state = agent["state"].as_str().unwrap_or_default();
        if transcript.session_id != session_id
            || transcript.path.is_none() && resolve_again(transcript, state)
        {
            transcript.session_id = session_id.to_owned();
            transcript.resolved = Instant::now();
            transcript.state = state.to_owned();
            transcript.path = transcript_path(key, provider, session_id);
            trace(format_args!(
                "{key} looked up at scan ({state}): {}",
                if transcript.path.is_some() {
                    "found"
                } else {
                    "missed"
                }
            ));
        }
        if transcript.path.is_none() {
            transcript.path = located(key, session_id);
            if transcript.path.is_some() {
                trace(format_args!("{key} found by its harness at scan"));
            }
        }
    }
}

/// Transcripts no lookup found yet, between agent scans: a harness's answer
/// is taken as soon as it came, and a miss is looked up again on its own
/// schedule rather than at the next agent scan, so a reply written meanwhile
/// is seen as it is written.
pub(super) fn resolve_pending(observed: &mut Observed) {
    for (key, transcript) in &mut observed.transcripts {
        if transcript.path.is_some() || transcript.session_id.is_empty() {
            continue;
        }
        transcript.path = located(key, &transcript.session_id);
        if transcript.path.is_some() {
            trace(format_args!("{key} found by its harness"));
        } else if resolve_again(transcript, &transcript.state) {
            transcript.resolved = Instant::now();
            transcript.path = transcript_path(key, &transcript.provider, &transcript.session_id);
            trace(format_args!(
                "{key} looked up again ({}): {}",
                transcript.state,
                if transcript.path.is_some() {
                    "found"
                } else {
                    "missed"
                }
            ));
        }
    }
}

/// A line on stderr about following live agents' transcripts, when
/// `VENDETTA_TRANSCRIPT_TRACE` is set: by process key and time only.
pub(super) fn trace(what: std::fmt::Arguments) {
    vendetta_instance::instance_local! {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    }
    if *ON.get_or_init(|| vendetta_instance::var_os("VENDETTA_TRANSCRIPT_TRACE").is_some()) {
        eprintln!(
            "transcript {} {what}",
            chrono::Utc::now().timestamp_millis()
        );
    }
}

/// Whether a transcript no lookup found yet is looked up again: once the
/// agent's state changes, as when the turn that writes it starts, each
/// [`RESOLVE_RUNNING`] while it runs, and each [`RESOLVE_RETRY`] otherwise.
pub(super) fn resolve_again(transcript: &Transcript, state: &str) -> bool {
    let every = if state == "running" {
        RESOLVE_RUNNING
    } else {
        RESOLVE_RETRY
    };
    transcript.state != state || transcript.resolved.elapsed() >= every
}

/// Transcripts the harnesses found for live agents, by process key: the
/// conversation asked for, the answer once there is one, and whether it was
/// asked again while the harness looked, so a miss is looked for once more.
pub(super) type Locating = HashMap<String, Asked>;
vendetta_instance::instance_local! {
    pub(super) static LOCATING: Mutex<Option<Locating>> = Mutex::new(None);
}

pub(super) struct Asked {
    pub(super) session: String,
    pub(super) answer: Option<Option<PathBuf>>,
    pub(super) again: bool,
}

/// The transcript the harness found for this agent's conversation, once it
/// answered.
pub(super) fn located(process_key: &str, session_id: &str) -> Option<PathBuf> {
    let mut locating = LOCATING.lock().unwrap();
    let locating = locating.get_or_insert_with(HashMap::new);
    match locating.get(process_key) {
        Some(asked) if asked.session == session_id && asked.answer.is_some() => {
            locating.remove(process_key)?.answer?
        }
        _ => None,
    }
}

/// Asks the agent's harness for its transcript on the `harness-calls`
/// thread; [`located`] takes the answer.
pub(super) fn locate_later(process_key: &str, provider: &str, session_id: &str) {
    let (session, provider) = (session_id.to_owned(), provider.to_owned());
    locate_with(process_key, session_id, move || {
        vendetta_agents::agents::harness::resolve_session_file(&provider, &session, None)
            .ok()
            .flatten()
    });
}

/// [`locate_later`] with `find` as the harness's lookup. Asked while the
/// harness still looks, it looks once more should that miss: the file may
/// have been written since it began (a turn's first reply). An unread miss
/// is replaced by a new look; an unread find stands.
pub(super) fn locate_with(
    process_key: &str,
    session_id: &str,
    find: impl Fn() -> Option<PathBuf> + Send + 'static,
) {
    let mut locating = LOCATING.lock().unwrap();
    let locating = locating.get_or_insert_with(HashMap::new);
    if let Some(asked) = locating
        .get_mut(process_key)
        .filter(|asked| asked.session == session_id)
    {
        match asked.answer {
            None => {
                asked.again = true;
                return;
            }
            Some(Some(_)) => return,
            Some(None) => {}
        }
    }
    locating.insert(
        process_key.to_owned(),
        Asked {
            session: session_id.to_owned(),
            answer: None,
            again: false,
        },
    );
    let (key, session) = (process_key.to_owned(), session_id.to_owned());
    let queued = vendetta_agents::agents::harness_link::later(move || {
        loop {
            let found = find();
            let mut locating = LOCATING.lock().unwrap();
            let Some(asked) = locating
                .get_or_insert_with(HashMap::new)
                .get_mut(&key)
                .filter(|asked| asked.session == session)
            else {
                return;
            };
            if found.is_none() && std::mem::take(&mut asked.again) {
                trace(format_args!(
                    "{key} looked for again: asked while its harness looked"
                ));
                continue;
            }
            asked.answer = Some(found);
            return;
        }
    });
    if !queued {
        locating.remove(process_key);
    }
}

pub(super) fn transcript_path(
    process_key: &str,
    provider: &str,
    session_id: &str,
) -> Option<PathBuf> {
    let (server, _, pid, start) = crate::control::methods::process_identity(process_key)?;
    let recorded =
        vendetta_agents::agents::history::session_file(server, provider, pid, start, session_id);
    if recorded.is_none() {
        locate_later(process_key, provider, session_id);
    }
    recorded
}
