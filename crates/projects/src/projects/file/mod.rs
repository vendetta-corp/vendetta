//! `vendetta.toml`, a project's file of always-running agents and schedules:
//! reading and checking it, the owner's trust in project folders, the
//! declared agents' bindings to their conversations, and what the worker's
//! reconciler last saw of each file. See `docs/project-file.md`.

mod check;
mod cli;
#[cfg(test)]
mod tests;
mod trust;
mod workflows;

pub use check::check_written;
pub(in crate::projects) use check::{Agent, Checked, check, inside_by_path, still_inside};
pub use cli::{Command, command};
#[cfg(test)]
pub(in crate::projects) use trust::Trusted;
#[cfg(test)]
use trust::items_in;
pub(in crate::projects) use trust::recorded;
pub(in crate::projects) use trust::{
    Trust, adopt_trust, approve_versions, canonical, content_hash, item, keep_approvals, trust,
    trust_shared, versions_in,
};
pub use trust::{adopt, start};
pub use trust::{approve, set_trust};
pub(crate) use workflows::check_declared;
pub use workflows::{Tables, workflow_schedules};
pub(in crate::projects) use workflows::{check_workflow, from_workflow};

use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_agents::agents::bindings::bump;
pub(in crate::projects) use vendetta_protocol::project_file::{
    AgentStatus, FileStatus, Listing, Pending, ScheduleStatus,
};

pub const MAX_FILE: u64 = 64 * 1024;
const MAX_AGENTS: usize = 32;
const MAX_SCHEDULES: usize = 64;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 100;
const MAX_BRIEF: usize = 32 * 1024;
const MAX_PROMPT: usize = 64 * 1024;
const MAX_TRUSTED: usize = 256;
const MAX_WORKFLOWS: usize = crate::workflows::resolve::MAX_APPLIED;
/// By project id; a folder's trust of before is not read.
const TRUST: &str = "projects-trust.json";
const TRUST_LOCK: &str = "project-trust.lock";

/// What a project's `vendetta.toml` holds on its default branch, as last
/// fetched (`branch.rs`): `None` when the branch has none, or no branch was
/// fetched yet. `folder` is a checkout of the repository.
pub(in crate::projects) fn read(folder: &Path) -> Result<Option<String>> {
    Ok(super::branch::read(folder)?.1.text)
}

/// A project root's file: a sandbox project's from the repository its
/// clone was made from, on this host, whose default branch it shares;
/// the host never opens the clone.
pub(in crate::projects) fn read_folder(folder: &str) -> Result<Option<String>> {
    read(&repository_of(folder))
}

/// The repository a project root's file is read from: a sandbox project's
/// own repository on this host, else the root itself.
pub(in crate::projects) fn repository_of(folder: &str) -> PathBuf {
    match vendetta_people::people::sandboxes::project_file::sandbox_of(folder) {
        Some(link) => link.sandbox.repo.clone(),
        None => PathBuf::from(folder),
    }
}

/// How long a root's project id is reused before its repository is read again.
const KEY_FRESH: std::time::Duration = std::time::Duration::from_secs(30);
/// Each root's project id, and when it was read.
type Keys = HashMap<String, (Option<String>, std::time::Duration)>;
vendetta_instance::instance_local! {
    static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
}

/// The project id a root's trust is kept by: its repository's
/// (`identity.rs`), a sandbox's clone its sandbox's own; `None` outside any
/// repository.
pub(in crate::projects) fn project_key(folder: &str) -> Option<String> {
    let mut keys = KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let keys = keys.get_or_insert_with(HashMap::new);
    // Called for every root and declaration of every pass: a coarse clock,
    // as a precise one may be a system call each time.
    let now = vendetta_protocol_rt::coarse_now();
    if let Some((key, at)) = keys.get(folder)
        && now.saturating_sub(*at) < KEY_FRESH
    {
        return key.clone();
    }
    // A sandbox's clone is its own project, apart from a checkout of the
    // same repository here (`sandboxes::places::own_id`).
    let own = vendetta_people::people::sandboxes::project_file::sandbox_of(folder)
        .and_then(|link| vendetta_people::people::sandboxes::places::own_id(&link.sandbox));
    let key = own.or_else(|| {
        super::identity::root(&repository_of(folder)).map(|root| {
            vendetta_people::people::sandboxes::places::own_id_of_repository(&root.main_top())
                .unwrap_or_else(|| {
                    super::identity::id(&root, vendetta_protocol::rpc::projects::HOST)
                })
        })
    });
    if keys.len() > 4096 {
        keys.clear();
    }
    keys.insert(folder.to_owned(), (key.clone(), now));
    key
}

/// Inside a sandbox nothing of project files runs: its host reads the file,
/// and only the owner trusts it there, from the chooser or the app.
fn refuse_inside() -> Result<()> {
    ensure!(
        !vendetta_base::settings::sandboxes::inside(),
        "sandbox_unsupported: a sandbox project's vendetta.toml is trusted and run from its host, from the chooser or the Vendetta app"
    );
    Ok(())
}

/// Nothing of a project file is trusted or run here: in a sandbox, or on a
/// host another worker made.
fn refuse_elsewhere() -> Result<()> {
    refuse_inside()?;
    ensure!(
        !super::registry::contained(),
        "{}: this host was made by another worker, and nothing a project's vendetta.toml declares runs on it",
        vendetta_protocol::rpc::hosts::PROVISIONED_HOST
    );
    Ok(())
}

/// The root of the project `cwd` is in: its repository's main checkout,
/// whichever worktree `cwd` is in. A folder in no repository has none.
pub(in crate::projects) fn root_of(cwd: &Path) -> Option<PathBuf> {
    let root = super::identity::root(cwd)?;
    let main = root.main_top();
    // A bare repository's worktrees have no main checkout to run in.
    if !main.join(".git").exists() {
        return None;
    }
    fs::canonicalize(main).ok().filter(|path| path.is_dir())
}

// ------------------------------------------------------------- the status

/// A file schedule as the owner decides on it.
pub(in crate::projects) fn schedule_status(
    schedule: &vendetta_scheduler::Schedule,
) -> Option<ScheduleStatus> {
    let source = schedule.source.as_ref()?;
    Some(ScheduleStatus {
        id: source.id.clone(),
        cron: schedule.cron.clone(),
        at: schedule.at.clone(),
        timezone: schedule.timezone.clone(),
        agent: source.agent.clone(),
        provider: schedule.provider.clone(),
        reuse: schedule.reuse,
        cwd: source.agent.is_none().then(|| schedule.cwd.clone()),
    })
}

/// A declared agent as the listing shows it.
pub(in crate::projects) fn agent_status(
    agent: &Agent,
    state: &'static str,
    reason: Option<String>,
    conversation_key: Option<String>,
) -> AgentStatus {
    AgentStatus {
        id: agent.id.clone(),
        name: agent.name.clone(),
        state,
        reason,
        conversation_key,
        manager: agent.managed_by.clone(),
        provider: agent.provider.as_str().to_owned(),
        model: agent.model.clone(),
        effort: agent.effort.clone(),
        manages: agent.manager,
        place: None,
    }
}

vendetta_instance::instance_local! {
    static STATUS: Mutex<Vec<FileStatus>> = Mutex::new(Vec::new());
}
pub(in crate::projects) fn publish(files: Vec<FileStatus>) {
    let mut status = STATUS.lock().unwrap();
    if *status != files {
        *status = files;
        bump();
    }
}

pub(super) fn files() -> Vec<FileStatus> {
    STATUS.lock().unwrap().clone()
}

/// `project_files`: each file with this worker's name, once it has one.
pub fn listing() -> Listing {
    let worker = super::registry::name();
    let mut files = files();
    for file in &mut files {
        file.worker.clone_from(&worker);
    }
    Listing { files }
}

/// Each project file's project and folder.
pub fn folders() -> Vec<(String, String)> {
    files()
        .into_iter()
        .map(|file| (file.project, file.folder))
        .collect()
}

/// The untrusted and invalid files, for the overview.
pub fn overview() -> Vec<vendetta_protocol::rpc::overview::FileSummary> {
    waiting(listing().files)
}

/// Those of `files` the overview shows.
pub fn waiting(files: Vec<FileStatus>) -> Vec<vendetta_protocol::rpc::overview::FileSummary> {
    files
        .into_iter()
        .filter(|file| file.state != "trusted" || !file.pending.is_empty())
        .map(|file| vendetta_protocol::rpc::overview::FileSummary {
            folder: file.folder,
            worker: file.worker,
            project: file.project,
            state: file.state.to_owned(),
            trusted: file.trusted,
            error: file.error,
            pending: file.pending,
        })
        .collect()
}
