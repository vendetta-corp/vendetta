//! Project file discovery, default-branch fetch loop, reading, trust
//! approval, workflow expansion, and status publication.

use super::{
    MAX_ROOTS, Reconciler, SCHEDULE_LOCK,
    agents::listed_run,
    state::{approved_only, bind, denied_everywhere, places_for},
};
use crate::projects::file::{self, Checked, FileStatus, agent_status, schedule_status};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::bindings::{self, Declared};
vendetta_instance::instance_local! {
    /// The default branches of the projects whose files the reconciler read
    /// last, for the fetch thread.
    static FETCHED: std::sync::Mutex<Vec<crate::projects::branch::DefaultRef>> =
        std::sync::Mutex::new(Vec::new());
}
/// Each project's default branch is fetched this often, so a push from
/// elsewhere is read.
const FETCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// The most projects fetched in one round.
const MAX_FETCHED: usize = 64;

/// Fetches each project's default branch now and then, one at a time, each
/// bounded; its moved ref wakes the reconciler.
pub(super) fn fetch_loop() {
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Project fetches", Duration::from_secs(120));
    let mut last: HashMap<PathBuf, Instant> = HashMap::new();
    // Each project's last failure, said once until it changes or clears: a
    // remote that needs a login fails every round.
    let mut failing: HashMap<PathBuf, String> = HashMap::new();
    loop {
        heartbeat.beat();
        let every = vendetta_protocol::timer("PROJECT_FETCH", FETCH_EVERY);
        let due: Vec<_> = FETCHED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|at| at.remote.is_some())
            .filter(|at| {
                last.get(&at.common)
                    .is_none_or(|when| when.elapsed() >= every)
            })
            .take(MAX_FETCHED)
            .cloned()
            .collect();
        for at in due {
            heartbeat.beat();
            last.insert(at.common.clone(), Instant::now());
            let failed = crate::projects::branch::fetch(&at)
                .err()
                .map(|error| format!("{error:#}"));
            if let Some(line) = fetch_change(&mut failing, &at.common, failed) {
                eprintln!("{line}");
            }
        }
        last.retain(|_, when| when.elapsed() < every * 4);
        failing.retain(|common, _| last.contains_key(common));
        thread::sleep(every.min(Duration::from_secs(30)));
    }
}

/// What to say of a fetch of `common` that `failed` or not: only a change.
pub(super) fn fetch_change(
    failing: &mut HashMap<PathBuf, String>,
    common: &Path,
    failed: Option<String>,
) -> Option<String> {
    let folder = common.display();
    match failed {
        Some(error) if failing.get(common) != Some(&error) => {
            failing.insert(common.to_owned(), error.clone());
            Some(format!("Project files: {folder}: {error}"))
        }
        Some(_) => None,
        None => failing
            .remove(common)
            .map(|_| format!("Project files: {folder}: fetched again")),
    }
}

impl Reconciler {
    /// The workflows each trusted file applies, by its project, as the
    /// owner approved them: a file that stopped checking, or can't be read,
    /// keeps its last; one gone from its branch has none.
    /// With a coordinator, those of the files this worker runs are sent up,
    /// and those other workers run are taken from it, so a project's agents
    /// read them on every worker.
    pub(super) fn publish_workflows(
        &self,
        trust: &file::Trust,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) {
        let mut projects: HashMap<String, Vec<String>> = HashMap::new();
        let mut add = |project: String, workflows: &[String]| {
            let names = projects.entry(project).or_default();
            for name in workflows {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        };
        let mut own: HashMap<String, Vec<String>> = HashMap::new();
        for (folder, seen) in &self.files {
            let Some(applied) = seen.applied.as_ref().filter(|_| trust.trusts(folder)) else {
                continue;
            };
            let id = file::project_key(folder);
            if !applied.workflows.is_empty() {
                let named = id.as_deref().and_then(crate::projects::registry::name_of);
                for project in std::iter::once(applied.project.clone()).chain(named) {
                    add(project, &applied.workflows);
                }
            }
            if let Some(id) = id {
                own.insert(id, applied.workflows.clone());
            }
        }
        let shared = crate::projects::registry::shared_workflows();
        for (id, workflows) in &shared {
            if own.contains_key(id) || !trust.projects.contains_key(id) {
                continue;
            }
            if let Some(project) = crate::projects::registry::name_of(id) {
                add(project, workflows);
            }
        }
        crate::workflows::resolve::set_project_files(projects);
        if !crate::projects::registry::coordinated() || !vendetta_base::link::linked() {
            return;
        }
        let store = crate::projects::registry::store();
        // One trusted whose file was never read here, as after a restart: what it says is not known.
        let unknown = |root: &String| {
            trust.trusts(root)
                && self
                    .files
                    .get(root)
                    .is_none_or(|seen| seen.applied.is_none())
        };
        let runs: BTreeSet<String> = self
            .roots
            .iter()
            .filter(|root| !unknown(root))
            .filter_map(|root| file::project_key(root))
            .filter(|id| store.runs_declared(id))
            .collect();
        for id in runs {
            let want = own.get(&id).cloned().unwrap_or_default();
            if shared.get(&id).cloned().unwrap_or_default() == want {
                continue;
            }
            heartbeat.beat();
            if let Err(error) = crate::projects::registry::share_workflows(&id, want) {
                eprintln!("Project files: workflows of {id} not sent: {error:#}");
            }
        }
    }

    /// The roots of the projects the worker knows: of agents running and
    /// recorded, of tmux sessions, and every trusted folder; and the project
    /// each is known as.
    pub(super) fn find_roots(&mut self) {
        // Each folder with the project it shows under, best evidence first:
        // a tmux session there, an agent running there, one recorded.
        let mut found: Vec<(String, String, u8)> = Vec::new();
        let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
        if let Some(live) = &self.live {
            // Another worker's agent, listed with a coordinator, names a folder
            // there, never one here, whatever this host has at that path.
            found.extend(
                live.iter()
                    .filter(|agent| agent.get("worker").is_none())
                    .map(|agent| (text(agent, "cwd"), text(agent, "project"), 1)),
            );
        }
        if let Ok((control, host)) = self.control() {
            let mut history = None;
            control.read(&mut |control| {
                history = control.call("list_history", json!({"limit": 2000})).ok();
            });
            if let Some(history) = history {
                found.extend(
                    history["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|entry| (text(entry, "cwd"), text(entry, "project"), 2)),
                );
            }
            if let Ok((_, sessions)) = host.sessions() {
                found.extend(
                    sessions
                        .into_iter()
                        .map(|session| (session.cwd, session.name, 0)),
                );
            }
        }
        // Every project's checkouts on this host, as their repository's root.
        let mut roots: BTreeSet<String> = crate::projects::registry::records()
            .unwrap_or_default()
            .iter()
            .flat_map(|record| record.checkouts.iter())
            .filter(|checkout| {
                checkout.place == vendetta_protocol::rpc::projects::HOST
                    && checkout.state == vendetta_protocol::rpc::projects::CheckoutState::Present
            })
            .filter_map(|checkout| file::root_of(Path::new(&checkout.path)))
            .filter_map(|root| root.to_str().map(str::to_owned))
            .take(MAX_ROOTS)
            .collect();
        let store = bindings::store().unwrap_or_default();
        let mut root_of: HashMap<String, Option<String>> = HashMap::new();
        let mut names: HashMap<String, Vec<(u8, String)>> = HashMap::new();
        for (cwd, project, tier) in found {
            if cwd.is_empty() {
                continue;
            }
            if !root_of.contains_key(&cwd) && roots.len() >= MAX_ROOTS {
                continue;
            }
            let root = root_of
                .entry(cwd.clone())
                .or_insert_with(|| {
                    file::root_of(Path::new(&cwd)).and_then(|root| root.to_str().map(str::to_owned))
                })
                .clone();
            let Some(root) = root else { continue };
            roots.insert(root.clone());
            if !project.is_empty() {
                names.entry(root).or_default().push((tier, project));
            }
        }
        roots.extend(store.agents.iter().map(|agent| agent.folder.clone()));
        // Each sandbox project's clone, read through its sandbox and known
        // as it: its agents run there.
        for (clone, sandbox) in vendetta_people::people::sandboxes::project_file::roots() {
            names.entry(clone.clone()).or_default().push((0, sandbox));
            roots.insert(clone);
        }
        // One root per project: a sandbox project's clone, where its agents
        // run, before a checkout of the same repository on this host.
        let mut by_project: HashMap<String, String> = HashMap::new();
        let clones: HashSet<String> = vendetta_people::people::sandboxes::project_file::roots()
            .into_iter()
            .map(|(clone, _)| clone)
            .collect();
        // Then its main checkout, then any other folder named before.
        let rank = |root: &String| {
            if clones.contains(root) {
                0
            } else if file::root_of(Path::new(root)).is_some_and(|main| main == Path::new(root)) {
                1
            } else {
                2
            }
        };
        for root in &roots {
            let Some(key) = file::project_key(root) else {
                continue;
            };
            if by_project
                .get(&key)
                .is_none_or(|kept| rank(root) < rank(kept))
            {
                by_project.insert(key, root.clone());
            }
        }
        let kept: HashSet<&String> = by_project.values().collect();
        roots.retain(|root| kept.contains(root) || file::project_key(root).is_none());
        // With a coordinator, one worker of those with a checkout runs a
        // project's declared agents: the others leave its file alone.
        // On a host another worker made none runs, so none is offered.
        let projects = crate::projects::registry::store();
        let contained = crate::projects::registry::contained();
        roots.retain(|root| {
            !contained && file::project_key(root).is_none_or(|key| projects.runs_declared(&key))
        });
        self.known_as = roots
            .iter()
            .filter_map(|root| {
                // Where the folder's declared agents already run, while that is
                // still a name it shows under; else the best evidence.
                let names = names.get(root);
                let declared = store
                    .agents
                    .iter()
                    .filter(|agent| agent.folder == *root && !agent.superseded)
                    .find_map(|agent| agent.spec.project.clone());
                let shown =
                    |name: &String| names.is_some_and(|names| names.iter().any(|(_, n)| n == name));
                declared
                    .filter(|name| names.is_none() || shown(name))
                    .or_else(|| {
                        names?
                            .iter()
                            .min_by_key(|(tier, _)| *tier)
                            .map(|(_, name)| name.clone())
                    })
                    .map(|name| (root.clone(), name))
            })
            .collect();
        self.roots = roots;
    }

    pub(super) fn read_files(&mut self) {
        let master = self.master();
        let mut fetched = Vec::new();
        for root in self.roots.clone() {
            // From the default branch, as last fetched: a sandbox project's
            // from its repository on this host.
            let read =
                crate::projects::branch::read(&file::repository_of(&root)).map(|(at, read)| {
                    if let Some(at) = at {
                        fetched.push(at);
                    }
                    // With no commit nothing was read: not fetched yet, or its ref is unreadable.
                    (read.text, !read.commit.is_empty())
                });
            let (text, known) = match read {
                Ok(read) => read,
                Err(error) => {
                    let seen = self.files.entry(root.clone()).or_default();
                    seen.error = Some(format!("{error:#}"));
                    seen.text = None;
                    continue;
                }
            };
            let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
                let seen = self.files.entry(root.clone()).or_default();
                seen.text = None;
                seen.error = None;
                seen.missing = true;
                if known {
                    seen.applied = Some(Checked::none(&root));
                }
                continue;
            };
            let seen = self.files.entry(root.clone()).or_default();
            seen.missing = false;
            let known_as = self.known_as.get(&root).cloned();
            if seen.text.as_deref() == Some(text.as_str())
                && seen.known_as == known_as
                && seen.error.is_none()
                && seen.checked.is_some()
            {
                continue;
            }
            // Checking resolves folders; do it only for a trusted file, or to
            // show an untrusted one's error.
            seen.known_as = known_as;
            match file::check(
                Path::new(&root),
                &text,
                master.as_deref(),
                seen.known_as.as_deref(),
            ) {
                Ok(checked) => {
                    seen.project = checked.project.clone();
                    seen.checked = Some(checked);
                    seen.error = None;
                }
                Err(error) => {
                    if seen.project.is_empty() {
                        seen.project = seen
                            .known_as
                            .clone()
                            .unwrap_or_else(|| vendetta_agents::agents::discovery::project(&root));
                    }
                    seen.error = Some(format!("{error:#}"));
                }
            }
            seen.text = Some(text);
        }
        *FETCHED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = fetched;
        // Files gone: none.
        let roots = self.roots.clone();
        self.files.retain(|root, _| roots.contains(root));
    }

    /// Schedules and bindings from each file.
    pub(super) fn apply(&mut self, trust: &file::Trust) -> Result<()> {
        let mut wanted: BTreeMap<String, Option<Checked>> = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        for (folder, seen) in &self.files {
            let trusted = trust.trusts(folder);
            let present = seen.text.is_some() || seen.error.is_some();
            let checked = if !trusted {
                None
            } else if seen.error.is_some() || seen.missing || !present {
                // An invalid, missing, or empty file changes nothing.
                invalid.insert(folder.clone());
                continue;
            } else {
                seen.checked.clone()
            };
            wanted.insert(folder.clone(), checked);
        }
        // Without a file: only folders with bindings or file schedules left.
        let store = bindings::store()?;
        let mut held: BTreeSet<String> = store
            .agents
            .iter()
            .map(|agent| agent.folder.clone())
            .collect();
        if let Ok(records) = vendetta_scheduler::records() {
            held.extend(
                records
                    .into_iter()
                    .filter_map(|record| record.schedule.source.map(|source| source.folder)),
            );
        }
        wanted.retain(|folder, checked| {
            checked.is_some() || held.contains(folder) || {
                self.files
                    .get(folder)
                    .is_some_and(|seen| seen.text.is_some())
            }
        });
        // A folder holding bindings or schedules that was never read (as
        // after a restart, its file gone) is a missing file: left as it is
        // while trusted.
        for folder in held.into_iter().filter(|folder| !invalid.contains(folder)) {
            if trust.trusts(&folder) && !wanted.contains_key(&folder) {
                continue;
            }
            wanted.entry(folder).or_insert(None);
        }
        let until = Instant::now() + vendetta_protocol::timer("SCHEDULE_LOCK", SCHEDULE_LOCK);
        for (folder, checked) in wanted {
            // Only what the owner approved applies: an id that left the
            // valid file loses its approval, and a new one waits for it.
            let checked = match checked {
                Some(checked) if trust.trusts(&folder) => {
                    let present = checked
                        .agents
                        .iter()
                        .map(|agent| file::item("agent", &agent.id))
                        .chain(checked.schedules.iter().filter_map(|schedule| {
                            Some(file::item("schedule", &schedule.source.as_ref()?.id))
                        }))
                        .chain(
                            checked
                                .workflows
                                .iter()
                                .map(|name| file::item("workflow", name)),
                        )
                        .collect();
                    file::keep_approvals(&folder, &present)?;
                    let approved = approved_only(checked, &file::trust()?);
                    let approved = self.as_approved(&folder, approved)?;
                    Some(self.with_workflows(&folder, approved))
                }
                other => other,
            };
            if let Some(seen) = self.files.get_mut(&folder) {
                seen.applied = checked.clone();
            }
            let schedules = checked
                .as_ref()
                .map(|checked| checked.schedules.clone())
                .unwrap_or_default();
            let seen = self.files.entry(folder.clone()).or_default();
            if seen.synced.as_ref() != Some(&schedules) {
                let desired = (!schedules.is_empty()).then(|| schedules.clone());
                let agents = &crate::scheduling::Worker;
                match vendetta_scheduler::sync_file(agents, &folder, desired, until) {
                    Ok(_) => seen.synced = Some(schedules),
                    Err(error) => {
                        eprintln!("Project files: {folder}: schedules: {error:#}");
                        // A run holds them: the next pass reads and applies again.
                        if error.is::<vendetta_scheduler::NotYet>() {
                            self.read_at = None;
                        }
                    }
                }
            }
            let trusted = trust.trusts(&folder);
            let live = self.everyone();
            bind(
                &folder,
                checked.as_ref(),
                trusted,
                &places_for(&folder),
                &live,
            )?;
        }
        Ok(())
    }

    /// Whether `folder` is a sandbox project shared with another person:
    /// then every change to its file waits for the owner.
    pub(super) fn shared(&self, folder: &str) -> bool {
        self.view.of(folder).is_some_and(|(sandbox, _)| {
            vendetta_people::people::peers::shares::current()
                .shares
                .iter()
                .any(|share| share.project == sandbox)
        })
    }

    /// The approved part of a trusted folder's file at the versions that
    /// apply. Unshared, every approved item applies as it reads now, which
    /// becomes its version. Shared, a changed item keeps its last approved
    /// version (an agent as its binding recorded it, a schedule as last
    /// synced) until the owner approves the change; one with no version yet
    /// takes the one it has now.
    pub(super) fn as_approved(&self, folder: &str, mut checked: Checked) -> Result<Checked> {
        let Some(text) = self.files.get(folder).and_then(|seen| seen.text.clone()) else {
            return Ok(checked);
        };
        let versions = file::versions_in(&text);
        let trust = file::trust()?;
        let shared = self.shared(folder);
        let is_new = |item: &str| {
            versions
                .get(item)
                .is_some_and(|now| trust.version(folder, item) != Some(now.as_str()))
        };
        let unversioned = |item: &str| trust.version(folder, item).is_none();
        let record: Vec<String> = versions
            .keys()
            .filter(|item| is_new(item) && (!shared || unversioned(item)))
            .cloned()
            .collect();
        if !record.is_empty() {
            file::approve_versions(folder, &versions, |item| record.iter().any(|r| r == item))?;
        }
        if !shared {
            return Ok(checked);
        }
        let changed = |item: &str| is_new(item) && !unversioned(item);
        let store = bindings::store()?;
        checked.agents = std::mem::take(&mut checked.agents)
            .into_iter()
            .filter_map(|agent| {
                if !changed(&file::item("agent", &agent.id)) {
                    return Some(agent);
                }
                store
                    .agents
                    .iter()
                    .find(|bound| {
                        bound.folder == folder && bound.id == agent.id && !bound.superseded
                    })
                    .and_then(file::recorded)
                    .map(|(recorded, _)| recorded)
            })
            .collect();
        let synced = self
            .files
            .get(folder)
            .and_then(|seen| seen.synced.clone())
            .unwrap_or_default();
        checked.schedules = std::mem::take(&mut checked.schedules)
            .into_iter()
            .filter_map(|schedule| {
                let id = schedule.source.as_ref()?.id.clone();
                if !changed(&file::item("schedule", &id)) {
                    return Some(schedule);
                }
                synced
                    .iter()
                    .find(|old| old.source.as_ref().is_some_and(|source| source.id == id))
                    .cloned()
            })
            .collect();
        Ok(checked)
    }

    /// A trusted file's project with what the workflows that apply there
    /// declare, as `NAME.ID`: one that does not check there adds nothing,
    /// and the file's note says why.
    pub(super) fn with_workflows(&mut self, folder: &str, mut checked: Checked) -> Checked {
        let mut projects = vec![checked.project.clone()];
        projects.extend(
            file::project_key(folder).and_then(|id| crate::projects::registry::name_of(&id)),
        );
        let projects: Vec<&str> = projects.iter().map(String::as_str).collect();
        let master = self.master();
        let mut problems = Vec::new();
        for declares in crate::workflows::resolve::declares(&projects, &checked.workflows) {
            match file::check_workflow(
                Path::new(folder),
                &checked.project,
                master.as_deref(),
                &declares.name,
                &declares.agents,
                &declares.schedules,
            ) {
                Ok((agents, schedules)) => {
                    checked.agents.extend(agents);
                    checked.schedules.extend(schedules);
                }
                Err(error) => problems.push(format!("workflow {}: {error:#}", declares.name)),
            }
        }
        if let Some(seen) = self.files.get_mut(folder) {
            seen.workflow_note = (!problems.is_empty()).then(|| problems.join("; "));
        }
        checked
    }

    /// Where `folder`'s repository's default branch is, read again with the files.
    pub(super) fn default_ref(&self, folder: &str) -> Option<crate::projects::branch::DefaultRef> {
        self.refs
            .borrow_mut()
            .entry(folder.to_owned())
            .or_insert_with(|| {
                let repository =
                    vendetta_base::project_identity::root(&file::repository_of(folder))?;
                crate::projects::branch::default_ref(&repository.common)
            })
            .clone()
    }

    pub(super) fn publish(&self, trust: &file::Trust) {
        let store = bindings::current().unwrap_or_default();
        let live = self.everyone();
        let mut files = Vec::new();
        for (folder, seen) in &self.files {
            let bound = store.agents.iter().any(|agent| agent.folder == *folder);
            if seen.text.is_none() && seen.error.is_none() && !(seen.missing && bound) {
                continue;
            }
            let trusted = trust.trusts(folder);
            let state = if !trusted {
                "untrusted"
            } else if seen.error.is_some() {
                "invalid"
            } else if seen.missing {
                "missing"
            } else {
                "trusted"
            };
            let mut agents = Vec::new();
            let mut pending = Vec::new();
            // In a shared sandbox project, an approved item changed since
            // it was approved waits for the owner too, its last version on.
            let versions = match (self.shared(folder), seen.text.as_deref()) {
                (true, Some(text)) => file::versions_in(text),
                _ => BTreeMap::new(),
            };
            let changed = |item: &str| {
                versions.get(item).is_some_and(|now| {
                    trust
                        .version(folder, item)
                        .is_some_and(|approved| approved != now)
                })
            };
            // The file as hashed, when it checks; else what its bindings
            // recorded, which runs on while it does not.
            let fresh = seen
                .checked
                .as_ref()
                .filter(|_| seen.error.is_none() && seen.text.is_some());
            // A workflow's, as applied.
            let from_workflows = seen
                .applied
                .iter()
                .flat_map(|applied| &applied.agents)
                .filter(|agent| file::from_workflow(&agent.id))
                .cloned();
            let declared: Vec<file::Agent> = match fresh {
                Some(checked) => checked
                    .agents
                    .iter()
                    .cloned()
                    .chain(from_workflows)
                    .collect(),
                None => store
                    .agents
                    .iter()
                    .filter(|agent| agent.folder == *folder && !agent.superseded)
                    .filter_map(|agent| file::recorded(agent).map(|(agent, _)| agent))
                    .collect(),
            };
            for declared in &declared {
                let id = &declared.id;
                let binding = store
                    .agents
                    .iter()
                    .find(|agent| agent.folder == *folder && agent.id == *id && !agent.superseded);
                let run = self.runs.get(&(folder.clone(), id.clone()));
                let (listed, ending) = binding.map_or((None, false), |binding| {
                    listed_run(binding, bindings::over(binding).as_deref(), &live)
                });
                let running = listed.is_some();
                let approved = trust.approves(folder, "agent", id);
                let (state, reason) = match binding {
                    _ if !trusted => ("untrusted", None),
                    _ if !approved && fresh.is_some() => (
                        "awaiting_approval",
                        Some("added to the file since you trusted it: approve it from the chooser or the app".into()),
                    ),
                    Some(binding) if binding.failed.is_some() => (
                        "failed",
                        binding.failed.as_ref().map(bindings::Failure::shown),
                    ),
                    Some(binding) if binding.paused => ("paused", None),
                    Some(binding) if binding.starting.is_some() => ("starting", None),
                    Some(binding) if binding.idle_stopped && !running => (
                        "idle_stopped",
                        Some("stopped while idle; a prompt, schedule, or team update starts it".into()),
                    ),
                    Some(_) if running => ("running", run.and_then(|run| run.note.clone())),
                    Some(_) if ending => ("waiting", Some("its last run is still ending".into())),
                    Some(binding)
                        if binding.place.is_none()
                            && let Some(why) =
                                denied_everywhere(folder, declared.provider.as_str()) =>
                    {
                        ("waiting_place", Some(why))
                    }
                    Some(binding) if binding.place.is_none() && declared.on.is_some() => (
                        "waiting_place",
                        declared.on.as_ref().map(|on| {
                            format!("no place matches on = {{ {} }}; it starts once one does", on.describe())
                        }),
                    ),
                    _ => ("waiting", run.and_then(|run| run.note.clone())),
                };
                let mut status = agent_status(
                    declared,
                    state,
                    reason,
                    binding.and_then(|binding| binding.conversation_key.clone()),
                );
                status.place = binding
                    .and_then(|binding| binding.place.as_ref())
                    .map(|placed| placed.place.clone());
                if trusted && fresh.is_some() && (!approved || changed(&file::item("agent", id))) {
                    pending.push(file::Pending::agent(status.clone()));
                }
                agents.push(status);
            }
            let runs = |agent: &Declared| {
                live.iter().any(|listed| {
                    ["conversation_key", "process_key"].iter().any(|field| {
                        listed[*field]
                            .as_str()
                            .is_some_and(|value| agent.names(value))
                    })
                })
            };
            for old in store
                .agents
                .iter()
                .filter(|agent| agent.folder == *folder && agent.superseded && runs(agent))
            {
                let Some((recorded, _)) = file::recorded(old) else {
                    continue;
                };
                agents.push(agent_status(
                    &recorded,
                    "superseded",
                    Some("no longer managed: its file changed or dropped it".into()),
                    old.conversation_key.clone(),
                ));
            }
            let branch = self
                .default_ref(folder)
                .map(|at| match at.remote {
                    Some(remote) => format!("{remote}/{}", at.branch),
                    None => at.branch,
                })
                .unwrap_or_default();
            files.push(FileStatus {
                folder: folder.clone(),
                worker: None,
                id: file::project_key(folder).unwrap_or_default(),
                branch,
                project: file::project_key(folder)
                    .and_then(|id| crate::projects::registry::name_of(&id))
                    .unwrap_or_else(|| seen.project.clone()),
                checked_as: seen.project.clone(),
                state,
                trusted,
                error: seen.error.clone(),
                note: note(
                    [
                        seen.checked
                            .as_ref()
                            .and_then(|checked| checked.note.clone()),
                        seen.workflow_note.clone(),
                    ]
                    .into_iter()
                    .flatten()
                    .reduce(|a, b| format!("{a}; {b}")),
                    fresh,
                ),
                pending: {
                    if trusted && let Some(checked) = fresh {
                        pending.extend(checked.schedules.iter().filter_map(|schedule| {
                            let shown = schedule_status(schedule)?;
                            (!trust.approves(folder, "schedule", &shown.id)
                                || changed(&file::item("schedule", &shown.id)))
                            .then(|| file::Pending::schedule(shown))
                        }));
                        pending.extend(
                            checked
                                .workflows
                                .iter()
                                .filter(|name| !trust.approves(folder, "workflow", name))
                                .map(|name| file::Pending::workflow(name.clone())),
                        );
                    }
                    pending
                },
                hash: file::content_hash(seen.text.as_deref()),
                workflows: fresh
                    .or(seen.applied.as_ref())
                    .map(|checked| checked.workflows.clone())
                    .unwrap_or_default(),
                // The file's as hashed, else those in effect; a workflow's in effect.
                schedules: match fresh {
                    Some(checked) => checked
                        .schedules
                        .iter()
                        .chain(seen.synced.iter().flatten().filter(|schedule| {
                            schedule
                                .source
                                .as_ref()
                                .is_some_and(|source| file::from_workflow(&source.id))
                        }))
                        .filter_map(schedule_status)
                        .collect(),
                    None => seen
                        .synced
                        .iter()
                        .flatten()
                        .filter_map(schedule_status)
                        .collect(),
                },
                agents,
            });
        }
        file::publish(files);
    }
}

/// What the owner should know of how a file reads: its own note, then the
/// workflows it names that the owner's config does not have.
pub(super) fn note(own: Option<String>, checked: Option<&Checked>) -> Option<String> {
    let unknown: Vec<&str> = checked
        .into_iter()
        .flat_map(|checked| &checked.workflows)
        .filter(|name| !crate::workflows::resolve::known(name))
        .map(String::as_str)
        .collect();
    let unknown = (!unknown.is_empty()).then(|| {
        format!(
            "workflows: none installed named {}; install it or take it out",
            unknown.join(", ")
        )
    });
    match (own, unknown) {
        (Some(own), Some(unknown)) => Some(format!("{own}; {unknown}")),
        (own, unknown) => own.or(unknown),
    }
}
