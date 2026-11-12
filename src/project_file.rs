//! `muxscope.toml`, a project's file of always-running agents and schedules:
//! reading and checking it, the owner's trust in project folders, the
//! declared agents' bindings to their conversations, and what the worker's
//! reconciler last saw of each file. See `docs/project-file.md`.
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub(crate) const FILE_NAME: &str = "muxscope.toml";
const MAX_FILE: u64 = 64 * 1024;
const MAX_AGENTS: usize = 32;
const MAX_SCHEDULES: usize = 64;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 100;
const MAX_BRIEF: usize = 32 * 1024;
const MAX_PROMPT: usize = 64 * 1024;
const MAX_TRUSTED: usize = 256;
pub(crate) const MAX_DECLARED: usize = 1024;
const MAX_STATE: u64 = 2 * 1024 * 1024;
const TRUST: &str = "project-trust.json";
const TRUST_LOCK: &str = "project-trust.lock";
const AGENTS: &str = "project-agents.json";
const AGENTS_LOCK: &str = "project-agents.lock";

// ---------------------------------------------------------------- the file

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    project: Option<String>,
    #[serde(default)]
    agents: BTreeMap<String, RawAgent>,
    #[serde(default)]
    schedules: BTreeMap<String, RawSchedule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    name: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    cwd: Option<String>,
    brief: Option<String>,
    manager: Option<RawManager>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawManager {
    Is(bool),
    Of(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchedule {
    cron: Option<String>,
    at: Option<String>,
    timezone: Option<String>,
    agent: Option<String>,
    provider: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    new: bool,
    #[serde(default)]
    reuse: bool,
    prompt: String,
}

/// A checked file: what the reconciler applies.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Checked {
    pub folder: String,
    pub project: String,
    /// Managers before their members.
    pub agents: Vec<Agent>,
    pub schedules: Vec<crate::scheduling::Schedule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Agent {
    pub id: String,
    pub name: Option<String>,
    pub provider: Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: String,
    pub brief: Option<String>,
    pub manager: bool,
    /// The declared agent whose team it is in.
    pub managed_by: Option<String>,
}

impl Agent {
    /// What a binding keeps of it, to resume it while its file is gone or invalid.
    pub(crate) fn spec(&self, project: &str) -> Spec {
        Spec {
            project: Some(project.to_owned()),
            name: self.name.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            manager: self.manager,
            managed_by: self.managed_by.clone(),
        }
    }
}

fn check_id(kind: &str, id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= MAX_ID
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')),
        "{kind} id {id:?} must be 1–{MAX_ID} of a-z, 0-9, _ and -"
    );
    Ok(())
}

fn check_text(what: &str, text: &str, limit: usize) -> Result<()> {
    ensure!(
        !text.trim().is_empty()
            && text.len() <= limit
            && !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "{what} must be 1–{limit} bytes of text"
    );
    Ok(())
}

/// A folder inside `folder`, given relative to it.
fn inside(folder: &Path, cwd: Option<&str>, what: &str) -> Result<String> {
    let relative = cwd.unwrap_or(".");
    ensure!(
        !Path::new(relative).is_absolute(),
        "{what}: cwd is relative to the project folder"
    );
    let resolved = fs::canonicalize(folder.join(relative))
        .ok()
        .filter(|path| path.is_dir())
        .with_context(|| format!("{what}: cwd {relative:?} is not a folder"))?;
    ensure!(
        resolved.starts_with(folder),
        "{what}: cwd {relative:?} leaves the project folder"
    );
    resolved
        .to_str()
        .map(str::to_owned)
        .context("cwd must be UTF-8")
}

/// That `cwd` is still a folder inside `folder`, as it was checked: a link
/// made since must not move a launch out of the project.
pub(crate) fn still_inside(folder: &str, cwd: &str) -> Result<()> {
    let resolved = fs::canonicalize(cwd)
        .ok()
        .filter(|path| path.is_dir())
        .with_context(|| format!("{cwd} is no longer a folder"))?;
    ensure!(
        resolved == Path::new(cwd) && resolved.starts_with(folder),
        "{cwd} now leads outside the project folder {folder}"
    );
    Ok(())
}

/// The provider a declared agent or schedule names, one Muxscope resumes.
fn resumable_provider(what: &str, name: Option<&str>) -> Result<Provider> {
    let provider = match name {
        Some(name) => {
            Provider::parse(name).with_context(|| format!("{what}: unknown provider {name:?}"))?
        }
        None => crate::harnesses::default_provider(),
    };
    ensure!(
        crate::schedule_dispatch::resumable(provider),
        "{what}: {provider} cannot be declared; use omp, codex, or claude, which Muxscope resumes"
    );
    Ok(provider)
}

/// Checks a file's text, as found in `folder` (canonical). `master` is the
/// Master's project, whose folder may declare nothing. `found` is the project
/// the folder is known as, its name when the file names none.
pub(crate) fn check(
    folder: &Path,
    text: &str,
    master: Option<&str>,
    found: Option<&str>,
) -> Result<Checked> {
    let raw: Raw = toml::from_str(text).map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    let folder_text = folder
        .to_str()
        .context("The project folder must be UTF-8")?;
    let project = match raw.project {
        Some(project) => {
            ensure!(
                !project.is_empty()
                    && project.len() <= 256
                    && !project.starts_with('-')
                    && !project.contains(':')
                    && !project.chars().any(char::is_control),
                "project {project:?} is not a usable project name"
            );
            project
        }
        None => found
            .map(str::to_owned)
            .or_else(|| {
                folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
            })
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 256
                    && !name.contains(':')
                    && !name.starts_with('-')
                    && !name.chars().any(char::is_control)
            })
            .context("Name the project with project = \"...\"; the folder's name will not do")?,
    };
    ensure!(
        master.is_none_or(|master| master != project),
        "This is the Master's project ({project}); the Master runs alone there, so it declares no agents or schedules"
    );
    crate::person::refuse_host("a project file's team")?;
    crate::machines::refuse_clone(folder_text)?;
    ensure!(
        raw.agents.len() <= MAX_AGENTS,
        "At most {MAX_AGENTS} agents"
    );
    ensure!(
        raw.schedules.len() <= MAX_SCHEDULES,
        "At most {MAX_SCHEDULES} schedules"
    );
    let mut agents = Vec::new();
    for (id, agent) in &raw.agents {
        check_id("Agent", id)?;
        let what = format!("agents.{id}");
        let provider = resumable_provider(&what, agent.provider.as_deref())?;
        if let Some(name) = &agent.name {
            check_text(&format!("{what}.name"), name, MAX_NAME)?;
            ensure!(!name.contains('\n'), "{what}.name is one line");
        }
        if let Some(brief) = &agent.brief {
            check_text(&format!("{what}.brief"), brief, MAX_BRIEF)?;
        }
        let choice = crate::harnesses::Choice {
            model: agent.model.clone(),
            effort: agent.effort.clone(),
        };
        crate::harnesses::arguments(provider, &choice).with_context(|| what.clone())?;
        let (manager, managed_by) = match &agent.manager {
            None | Some(RawManager::Is(false)) => (false, None),
            Some(RawManager::Is(true)) => (true, None),
            Some(RawManager::Of(of)) => {
                ensure!(
                    raw.agents.contains_key(of),
                    "{what}.manager names {of:?}, which is not an agent in this file"
                );
                ensure!(of != id, "{what} cannot manage itself");
                (false, Some(of.clone()))
            }
        };
        agents.push(Agent {
            id: id.clone(),
            name: agent.name.clone(),
            provider,
            model: agent.model.clone(),
            effort: agent.effort.clone(),
            cwd: inside(folder, agent.cwd.as_deref(), &what)?,
            brief: agent.brief.clone(),
            manager,
            managed_by,
        });
    }
    // A manager is one whose team another names; no cycles.
    let named: BTreeSet<String> = agents.iter().filter_map(|a| a.managed_by.clone()).collect();
    for agent in &mut agents {
        agent.manager |= named.contains(&agent.id);
    }
    let parent: HashMap<String, Option<String>> = agents
        .iter()
        .map(|agent| (agent.id.clone(), agent.managed_by.clone()))
        .collect();
    let depth = |id: &str| -> Result<usize> {
        let mut seen = BTreeSet::new();
        let mut at = id.to_owned();
        while let Some(Some(up)) = parent.get(&at) {
            ensure!(
                seen.insert(at.clone()),
                "agents.{id}: its managers form a cycle"
            );
            at = up.clone();
        }
        Ok(seen.len())
    };
    let mut ordered = Vec::with_capacity(agents.len());
    for agent in agents {
        ordered.push((depth(&agent.id)?, agent));
    }
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    let agents: Vec<Agent> = ordered.into_iter().map(|(_, agent)| agent).collect();

    let mut schedules = Vec::new();
    for (id, schedule) in &raw.schedules {
        check_id("Schedule", id)?;
        let what = format!("schedules.{id}");
        check_text(&format!("{what}.prompt"), &schedule.prompt, MAX_PROMPT)?;
        let (provider, cwd, reuse) = match &schedule.agent {
            Some(name) => {
                let agent = agents
                    .iter()
                    .find(|agent| agent.id == *name)
                    .with_context(|| {
                        format!("{what}.agent names {name:?}, which is not an agent in this file")
                    })?;
                ensure!(
                    schedule.provider.is_none()
                        && schedule.cwd.is_none()
                        && !schedule.new
                        && !schedule.reuse,
                    "{what}: a schedule for a declared agent takes its provider and folder; leave out provider, cwd, new, and reuse"
                );
                (agent.provider, agent.cwd.clone(), false)
            }
            None => {
                ensure!(
                    !(schedule.new && schedule.reuse),
                    "{what}: choose new or reuse, not both"
                );
                let provider = match schedule.provider.as_deref() {
                    Some(name) => Provider::parse(name)
                        .filter(|p| crate::providers::LAUNCHABLE.contains(p))
                        .with_context(|| format!("{what}: unsupported provider {name:?}"))?,
                    None => crate::harnesses::default_provider(),
                };
                (
                    provider,
                    inside(folder, schedule.cwd.as_deref(), &what)?,
                    schedule.reuse,
                )
            }
        };
        let at = schedule
            .at
            .as_deref()
            .map(crate::scheduling::normalize_at)
            .transpose()
            .with_context(|| format!("{what}.at"))?;
        let record = crate::scheduling::Schedule {
            id: schedule_id(folder_text, id),
            cron: schedule.cron.clone(),
            at,
            timezone: schedule.timezone.clone(),
            enabled: true,
            provider: provider.as_str().to_owned(),
            session_id: None,
            session_file: None,
            reuse,
            cwd,
            tmux_session: project.clone(),
            prompt: schedule.prompt.clone(),
            master: false,
            guard: None,
            source: Some(crate::scheduling::Source {
                kind: "file".into(),
                folder: folder_text.to_owned(),
                id: id.clone(),
                agent: schedule.agent.clone(),
            }),
            plugin: None,
        };
        crate::scheduling::validate(&record).with_context(|| what.clone())?;
        schedules.push(record);
    }
    Ok(Checked {
        folder: folder_text.to_owned(),
        project,
        agents,
        schedules,
    })
}

/// A file schedule's id in the scheduler.
pub(crate) fn schedule_id(folder: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(folder.as_bytes()));
    format!("{}{}-{id}", SCHEDULE_PREFIX, &digest[..12])
}

pub(crate) const SCHEDULE_PREFIX: &str = "file-";

/// What a folder's `muxscope.toml` holds: `None` when there is none.
/// Refuses a file that is a link, not ours, or too big.
pub(crate) fn read(folder: &Path) -> Result<Option<String>> {
    let path = folder.join(FILE_NAME);
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            bail!("{FILE_NAME} is a symbolic link; Muxscope reads only a regular file")
        }
        Err(error) => return Err(error).context(format!("Open {}", path.display())),
    };
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "{FILE_NAME} is not a regular file");
    ensure!(
        meta.uid() == muxscope_protocol::process::uid(),
        "{FILE_NAME} belongs to another user"
    );
    ensure!(meta.len() <= MAX_FILE, "{FILE_NAME} is over 64 KiB");
    let mut text = String::new();
    file.take(MAX_FILE + 1).read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= MAX_FILE, "{FILE_NAME} is over 64 KiB");
    Ok(Some(text))
}

/// The folder whose project `cwd` is in: its git root, or itself.
pub(crate) fn root_of(cwd: &Path) -> Option<PathBuf> {
    let found = cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd);
    fs::canonicalize(found).ok().filter(|path| path.is_dir())
}

// ---------------------------------------------------------- private stores

fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

fn load<T: serde::de::DeserializeOwned + Default>(dir: &Path, name: &str) -> Result<T> {
    let file = match muxscope_protocol::open_state_file(dir, name, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(T::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_STATE + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_STATE,
        "{name} exceeds its size limit"
    );
    serde_json::from_slice(&raw).with_context(|| format!("Invalid {name}"))
}

fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let raw = serde_json::to_vec(value)?;
    ensure!(
        raw.len() as u64 <= MAX_STATE,
        "{name} exceeds its size limit"
    );
    let temporary = dir.join(format!(
        ".{}.{name}.tmp",
        muxscope_protocol::process::uuid()?
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(name))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn update_in<S, T>(
    dir: &Path,
    name: &str,
    lock: &str,
    change: impl FnOnce(&mut S) -> Result<T>,
) -> Result<T>
where
    S: serde::de::DeserializeOwned + Serialize + Default + PartialEq + Clone,
{
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, lock, true)?;
    lock.lock()?;
    let before: S = load(dir, name)?;
    let mut store = before.clone();
    let result = change(&mut store)?;
    if store != before {
        save(dir, name, &store)?;
        bump();
    }
    Ok(result)
}

// ------------------------------------------------------------------ trust

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Trust {
    #[serde(default)]
    pub folders: BTreeMap<String, Trusted>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Trusted {
    pub dev: u64,
    pub ino: u64,
    pub trusted_ms: i64,
    /// What the owner approved in the folder's file, as `agent:ID` and
    /// `schedule:ID`: everything in it when they trusted it, then each id
    /// added since. An id leaving the file leaves this too.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub approved: BTreeSet<String>,
}

impl Trusted {
    /// Whether this entry still names the folder at its path.
    fn live(&self, folder: &str) -> bool {
        fs::metadata(folder).is_ok_and(|meta| meta.dev() == self.dev && meta.ino() == self.ino)
    }
}

/// An approval's key: `agent:ID` or `schedule:ID`.
pub(crate) fn item(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

impl Trust {
    /// Whether `folder` (canonical) is trusted: the same folder, not one
    /// made again at its path.
    pub(crate) fn trusts(&self, folder: &str) -> bool {
        self.folders
            .get(folder)
            .is_some_and(|trusted| trusted.live(folder))
    }

    /// Whether the owner approved `kind` `id` in a trusted `folder`.
    pub(crate) fn approves(&self, folder: &str, kind: &str, id: &str) -> bool {
        self.trusts(folder) && self.folders[folder].approved.contains(&item(kind, id))
    }
}

/// The agent and schedule ids a file's text names, valid or not, as
/// approval keys.
pub(crate) fn items_in(text: &str) -> BTreeSet<String> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return BTreeSet::new();
    };
    let mut items = BTreeSet::new();
    for (section, kind) in [("agents", "agent"), ("schedules", "schedule")] {
        if let Some(entries) = table.get(section).and_then(toml::Value::as_table) {
            items.extend(entries.keys().map(|id| item(kind, id)));
        }
    }
    items
}

pub(crate) fn trust() -> Result<Trust> {
    load(&directory(), TRUST)
}

/// The canonical folder a path names.
pub(crate) fn canonical(path: &str) -> Result<String> {
    let path = Path::new(path);
    ensure!(
        path.is_absolute(),
        "Give the project folder's absolute path"
    );
    let resolved = fs::canonicalize(path)
        .ok()
        .filter(|path| path.is_dir())
        .with_context(|| format!("{} is not a folder", path.display()))?;
    resolved
        .to_str()
        .map(str::to_owned)
        .context("The folder's path must be UTF-8")
}

/// Trusts or stops trusting a folder; the caller checked it is the owner.
/// Trusting a folder approves everything its file declares now. A folder
/// that is gone is untrusted by the path it was trusted at.
/// A file's content as clients were shown it: the SHA-256 of its text, or
/// empty when there is none.
pub(crate) fn content_hash(text: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    text.map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
        .unwrap_or_default()
}

/// Refuses, with `changed`, a decision about a file that is no longer what
/// the owner was shown, and one about a file that does not check, whose
/// listing could not show what it runs; returns its text.
fn as_shown(folder: &str, shown: &str, master: Option<&str>) -> Result<Option<String>> {
    let text = read(Path::new(folder))?;
    ensure!(
        content_hash(text.as_deref()) == shown,
        "changed: {folder}'s muxscope.toml changed since it was shown; look at it again"
    );
    if let Some(text) = text.as_deref().filter(|text| !text.trim().is_empty()) {
        // As the worker checked it: by the project the folder is known as.
        let known_as = files()
            .into_iter()
            .find(|file| file.folder == folder)
            .map(|file| file.project);
        check(Path::new(folder), text, master, known_as.as_deref()).map_err(|error| {
            anyhow::anyhow!(
                "{folder}'s muxscope.toml does not check, so nothing in it can be trusted or approved: {error:#}"
            )
        })?;
    }
    Ok(text)
}

pub(crate) fn set_trust(
    folder: &str,
    trusted: bool,
    shown: Option<&str>,
    master: Option<&str>,
) -> Result<Value> {
    if !trusted {
        let stored = Path::new(folder).is_absolute().then(|| folder.to_owned());
        let folder = match canonical(folder) {
            Ok(folder) => folder,
            Err(error) => stored
                .filter(|path| trust().is_ok_and(|trust| trust.folders.contains_key(path)))
                .ok_or(error)?,
        };
        update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
            store.folders.remove(&folder);
            Ok(())
        })?;
        return Ok(json!({"folder": folder, "trusted": false}));
    }
    let folder = canonical(folder)?;
    let meta = fs::metadata(&folder)?;
    // What trusting approves is the file the owner was shown.
    let shown = shown.context("Trusting a folder takes the hash of the file you were shown")?;
    let approved = as_shown(&folder, shown, master)?
        .map(|text| items_in(&text))
        .unwrap_or_default();
    update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
        if store.trusts(&folder) {
            return Ok(());
        }
        // Folders gone or made again count for nothing.
        store.folders.retain(|path, trusted| trusted.live(path));
        ensure!(
            store.folders.len() < MAX_TRUSTED,
            "At most {MAX_TRUSTED} trusted folders"
        );
        store.folders.insert(
            folder.clone(),
            Trusted {
                dev: meta.dev(),
                ino: meta.ino(),
                trusted_ms: chrono::Utc::now().timestamp_millis(),
                approved: approved.clone(),
            },
        );
        Ok(())
    })?;
    Ok(json!({"folder": folder, "trusted": true}))
}

/// The owner approves an agent or schedule added to a trusted folder's file.
pub(crate) fn approve(
    folder: &str,
    kind: &str,
    id: &str,
    shown: &str,
    master: Option<&str>,
) -> Result<Value> {
    ensure!(
        matches!(kind, "agent" | "schedule"),
        "Approve an agent or a schedule"
    );
    check_id(if kind == "agent" { "Agent" } else { "Schedule" }, id)?;
    let folder = canonical(folder)?;
    let text = as_shown(&folder, shown, master)?.unwrap_or_default();
    ensure!(
        items_in(&text).contains(&item(kind, id)),
        "{folder}'s muxscope.toml has no {kind} {id}"
    );
    update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
        ensure!(store.trusts(&folder), "{folder} is not trusted");
        let entry = store.folders.get_mut(&folder).expect("trusted");
        ensure!(
            entry.approved.len() < 4 * (MAX_AGENTS + MAX_SCHEDULES),
            "Too many approvals"
        );
        entry.approved.insert(item(kind, id));
        Ok(())
    })?;
    bump();
    Ok(json!({"folder": folder, "kind": kind, "id": id, "approved": true}))
}

/// Keeps only the approvals `present` in a trusted folder's valid file: an id
/// that left it needs approval again to come back.
pub(crate) fn keep_approvals(folder: &str, present: &BTreeSet<String>) -> Result<()> {
    update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
        if let Some(entry) = store.folders.get_mut(folder) {
            entry.approved.retain(|item| present.contains(item));
        }
        Ok(())
    })
}

// ------------------------------------------------------- declared agents

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Store {
    #[serde(default)]
    pub agents: Vec<Declared>,
}

/// One declared agent's binding to its conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declared {
    pub folder: String,
    pub id: String,
    pub provider: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failure>,
    /// Left running unmanaged after its provider or folder changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superseded: bool,
    /// Its folder is no longer trusted: it runs on unmanaged until trusted again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
    /// A start in flight: its outcome is unknown until it clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<i64>,
    pub spec: Spec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Failure {
    pub reason: String,
    pub at_ms: i64,
    /// What happened, for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Failure {
    pub(crate) fn new(reason: &str, detail: Option<String>) -> Self {
        Self {
            reason: reason.into(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            detail: detail.map(|detail| detail.chars().take(300).collect()),
        }
    }

    /// The reason, with what happened.
    pub(crate) fn shown(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}: {detail}", self.reason),
            None => self.reason.clone(),
        }
    }
}

/// What the last checked file said, but its brief.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spec {
    /// The project its Agents window is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manager: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
}

impl Declared {
    /// The agent as its binding last recorded it, without its brief, and its
    /// project: what resumes it while its file is gone or invalid.
    pub(crate) fn recorded(&self) -> Option<(Agent, String)> {
        let provider = Provider::parse(&self.provider)?;
        let project = self
            .spec
            .project
            .clone()
            .unwrap_or_else(|| crate::codex::project(&self.folder));
        Some((
            Agent {
                id: self.id.clone(),
                name: self.spec.name.clone(),
                provider,
                model: self.spec.model.clone(),
                effort: self.spec.effort.clone(),
                cwd: self.cwd.clone(),
                brief: None,
                manager: self.spec.manager,
                managed_by: self.spec.managed_by.clone(),
            },
            project,
        ))
    }

    /// Its key in teams, mutes, and names: the conversation's, else the process's.
    pub(crate) fn key(&self) -> Option<&str> {
        self.conversation_key
            .as_deref()
            .or(self.process_key.as_deref())
    }

    pub(crate) fn names(&self, key: &str) -> bool {
        self.conversation_key.as_deref() == Some(key) || self.process_key.as_deref() == Some(key)
    }

    /// Managed: neither superseded nor left by an untrusted file.
    pub(crate) fn active(&self) -> bool {
        !self.superseded && !self.untrusted
    }
}

pub(crate) fn store() -> Result<Store> {
    load(&directory(), AGENTS)
}

/// The declared agents, reread only when their file changes; for listings.
pub(crate) fn current() -> Result<std::sync::Arc<Store>, String> {
    // Each save renames a new file in: its inode tells.
    type Stamp = Option<(std::time::SystemTime, u64, u64)>;
    type Cached = Option<(Stamp, Result<std::sync::Arc<Store>, String>)>;
    static CACHE: Mutex<Cached> = Mutex::new(None);
    let stamp: Stamp = fs::metadata(directory().join(AGENTS))
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len(), meta.ino())));
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, store)) = cache.as_ref()
        && *cached == stamp
    {
        return store.clone();
    }
    let store = store()
        .map(std::sync::Arc::new)
        .map_err(|error| format!("{error:#}"));
    *cache = Some((stamp, store.clone()));
    store
}

pub(crate) fn update<T>(change: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    update_in(&directory(), AGENTS, AGENTS_LOCK, |store: &mut Store| {
        let result = change(store)?;
        ensure!(
            store.agents.len() <= MAX_DECLARED,
            "Too many declared agents"
        );
        Ok(result)
    })
}

/// The managed declared agent behind a conversation or process key.
pub(crate) fn declared(key: &str) -> Option<Declared> {
    if key.is_empty() {
        return None;
    }
    current()
        .ok()?
        .agents
        .iter()
        .find(|agent| agent.active() && agent.names(key))
        .cloned()
}

/// Whether either key of an agent is a managed declared agent's.
pub(crate) fn is_declared(conversation: &str, process: &str) -> bool {
    let Ok(store) = current() else {
        return false;
    };
    store.agents.iter().any(|agent| {
        agent.active()
            && ([conversation, process]
                .iter()
                .any(|key| !key.is_empty() && agent.names(key)))
    })
}

/// The owner stopped it: it is not started again until they start it.
/// Returns the bindings this paused, which `unpause` takes back.
pub(crate) fn pause(keys: &[&str]) -> Result<Vec<(String, String)>> {
    update(|store| {
        let mut paused = Vec::new();
        for agent in &mut store.agents {
            if agent.active()
                && !agent.paused
                && keys.iter().any(|key| !key.is_empty() && agent.names(key))
            {
                agent.paused = true;
                paused.push((agent.folder.clone(), agent.id.clone()));
            }
        }
        Ok(paused)
    })
}

/// Takes back `pause`'s pause of those bindings among `paused` that `keys`
/// name: their stop failed, and they still run.
pub(crate) fn unpause(paused: &[(String, String)], keys: &[String]) -> Result<()> {
    if paused.is_empty() {
        return Ok(());
    }
    update(|store| {
        for agent in &mut store.agents {
            if paused
                .iter()
                .any(|(folder, id)| agent.folder == *folder && agent.id == *id)
                && keys.iter().any(|key| !key.is_empty() && agent.names(key))
            {
                agent.paused = false;
            }
        }
        Ok(())
    })
}

/// The owner deleted its conversation: paused, and its next start fresh.
pub(crate) fn forget_conversations(keys: &[String]) -> Result<()> {
    update(|store| {
        store
            .agents
            .retain(|agent| !(agent.superseded && keys.iter().any(|key| agent.names(key))));
        for agent in &mut store.agents {
            if keys.iter().any(|key| agent.names(key)) {
                agent.paused = true;
                agent.conversation_key = None;
                agent.process_key = None;
                agent.session_id = None;
                agent.starting = None;
            }
        }
        Ok(())
    })
}

/// The owner resumes a declared agent's conversation by hand: its pause and
/// failure clear, and the start fence is set for that resume, so the
/// reconciler waits for it rather than starting its own. Returns the binding
/// it claimed, or none when no managed binding names `keys`.
pub(crate) fn claim_owner_resume(keys: &[&str]) -> Result<Option<(String, String, i64)>> {
    update(|store| {
        let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.active() && keys.iter().any(|key| !key.is_empty() && agent.names(key))
        }) else {
            return Ok(None);
        };
        ensure!(
            agent.starting.is_none(),
            "declared: {} is starting already",
            agent.id
        );
        let now = chrono::Utc::now().timestamp_millis();
        agent.paused = false;
        agent.failed = None;
        agent.starting = Some(now);
        Ok(Some((agent.folder.clone(), agent.id.clone(), now)))
    })
    .inspect(|claim| {
        // As start_declared, the owner's start resets its backoff.
        if let Some((folder, id, _)) = claim {
            RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
        }
    })
}

/// Settles an owner's resume: a failed one may have launched, so it is not
/// repeated on its own.
pub(crate) fn settle_owner_resume(
    claim: &(String, String, i64),
    failed: Option<String>,
) -> Result<()> {
    let Some(detail) = failed else {
        return Ok(());
    };
    update(|store| {
        if let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.folder == claim.0 && agent.id == claim.1 && agent.starting == Some(claim.2)
        }) {
            agent.starting = None;
            agent.failed = Some(Failure::new("start_uncertain", Some(detail.clone())));
        }
        Ok(())
    })
}

/// The owner starts a paused or failed agent.
pub(crate) fn start(folder: &str, id: &str) -> Result<Value> {
    let folder = canonical(folder)?;
    update(|store| {
        let agent = store
            .agents
            .iter_mut()
            .find(|agent| agent.folder == folder && agent.id == id && agent.active())
            .with_context(|| format!("{folder} declares no agent {id} Muxscope has seen"))?;
        // Clearing a start in flight would lose the agent it starts.
        ensure!(agent.starting.is_none(), "{id} is starting already");
        agent.paused = false;
        agent.failed = None;
        // One that never named its conversation starts a fresh one.
        if agent.session_id.is_none() {
            agent.process_key = None;
            agent.conversation_key = None;
        }
        Ok(())
    })?;
    RESTARTS
        .lock()
        .unwrap()
        .push((folder.clone(), id.to_owned()));
    bump();
    Ok(json!({"folder": folder, "id": id, "started": true}))
}

/// Starts the owner asked for since the reconciler last looked: they reset
/// an agent's backoff.
pub(crate) static RESTARTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

// ------------------------------------------------------------- the status

/// What the reconciler last saw of each project file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileStatus {
    pub folder: String,
    pub project: String,
    /// `untrusted`, `invalid`, `missing`, or `trusted`.
    #[serde(deserialize_with = "file_state")]
    pub state: Known,
    /// Whether its folder is trusted. A file that does not check is
    /// `untrusted` with an `error` in an untrusted folder, which nobody can
    /// trust until it checks, and `invalid` in a trusted one, which the owner
    /// can untrust; `missing` is always trusted.
    pub trusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The file's content hash, which trusting and approving take back.
    pub hash: String,
    pub agents: Vec<AgentStatus>,
    pub schedules: Vec<ScheduleStatus>,
    /// Agents and schedules added to a trusted file that wait for the
    /// owner's approval.
    pub pending: Vec<Pending>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pending {
    /// `agent` or `schedule`.
    #[serde(deserialize_with = "item_kind")]
    pub kind: Known,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleStatus>,
}

impl Pending {
    pub(crate) fn agent(agent: AgentStatus) -> Self {
        Self {
            kind: "agent",
            id: agent.id.clone(),
            agent: Some(agent),
            schedule: None,
        }
    }

    pub(crate) fn schedule(schedule: ScheduleStatus) -> Self {
        Self {
            kind: "schedule",
            id: schedule.id.clone(),
            agent: None,
            schedule: Some(schedule),
        }
    }
}

/// A file schedule as the owner decides on it: when and what it starts, but
/// not its prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScheduleStatus {
    /// Its id in the file.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// The declared agent it prompts; else it starts `provider`, new each run
    /// or reusing its first run's conversation, in `cwd`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub provider: String,
    pub reuse: bool,
    /// The folder it starts in, absolute: the file's `cwd` resolved inside
    /// the project folder. Absent when it prompts a declared agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

impl ScheduleStatus {
    pub(crate) fn of(schedule: &crate::scheduling::Schedule) -> Option<Self> {
        let source = schedule.source.as_ref()?;
        Some(Self {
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AgentStatus {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `running`, `starting`, `waiting`, `paused`, `failed`, `superseded`,
    /// `awaiting_approval`, or `untrusted`.
    #[serde(deserialize_with = "agent_state")]
    pub state: Known,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The id of its declared manager in the same file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// It leads a team.
    pub manages: bool,
}

impl AgentStatus {
    pub(crate) fn of(
        agent: &Agent,
        state: &'static str,
        reason: Option<String>,
        conversation_key: Option<String>,
    ) -> Self {
        Self {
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
        }
    }
}

/// A value from a fixed set, which a client reads back as one of them.
pub(crate) type Known = &'static str;

/// One of `known`, as the listing names it: a client reads back exactly
/// the values the worker writes, and refuses any other.
fn one_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    known: &[&'static str],
) -> std::result::Result<&'static str, D::Error> {
    let value = String::deserialize(deserializer)?;
    known
        .iter()
        .find(|known| **known == value)
        .copied()
        .ok_or_else(|| {
            serde::de::Error::custom(format!("unknown {value:?}, expected one of {known:?}"))
        })
}

fn file_state<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(
        deserializer,
        &["untrusted", "invalid", "missing", "trusted"],
    )
}

fn agent_state<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(
        deserializer,
        &[
            "running",
            "starting",
            "waiting",
            "paused",
            "failed",
            "superseded",
            "awaiting_approval",
            "untrusted",
        ],
    )
}

fn item_kind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(deserializer, &["agent", "schedule"])
}

/// A `project_files` reply, as a client reads it back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Listing {
    pub files: Vec<FileStatus>,
}

static STATUS: Mutex<Vec<FileStatus>> = Mutex::new(Vec::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Changes whenever a project file's status or a declared agent changes, so
/// the worker's watcher can tell subscribers.
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

pub(crate) fn publish(files: Vec<FileStatus>) {
    let mut status = STATUS.lock().unwrap();
    if *status != files {
        *status = files;
        bump();
    }
}

pub(crate) fn files() -> Vec<FileStatus> {
    STATUS.lock().unwrap().clone()
}

/// `project_files`.
pub(crate) fn listing() -> Value {
    json!({ "files": files() })
}

/// The untrusted and invalid files, for the overview.
pub(crate) fn overview() -> Vec<Value> {
    files()
        .into_iter()
        .filter(|file| file.state != "trusted" || !file.pending.is_empty())
        .map(|file| {
            json!({"folder": file.folder, "project": file.project,
            "state": file.state, "trusted": file.trusted, "error": file.error,
            "pending": file.pending})
        })
        .collect()
}

/// `declared` for a `list_agents` or `list_history` entry, from one store read.
pub(crate) fn mark(entries: &mut [Value]) {
    let Ok(store) = current() else {
        return;
    };
    for entry in entries {
        let conversation = entry["conversation_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let process = entry["process_key"].as_str().unwrap_or_default().to_owned();
        let found = store.agents.iter().find(|agent| {
            agent.active()
                && [&conversation, &process]
                    .iter()
                    .any(|key| !key.is_empty() && agent.names(key))
        });
        if let Some(agent) = found {
            entry["declared"] = json!({"folder": agent.folder, "id": agent.id, "paused": agent.paused,
                "failed": agent.failed.as_ref().map(|failed| &failed.reason)});
        }
    }
}

// -------------------------------------------------------------------- CLI

#[derive(clap::Subcommand)]
pub enum Command {
    /// Project files Muxscope found, and each declared agent's state. Trust a
    /// folder, or start a paused or failed agent, from the chooser or the
    /// Muxscope app: only the owner may, and a shell cannot prove it is them.
    Status,
}

pub fn command(command: Command) -> Result<()> {
    let client = muxscope_protocol::Client::connect(&muxscope_protocol::socket_path()?, "project")
        .context("The worker is not running")?;
    match command {
        Command::Status => {
            let value = client.call("project_files", json!({}))?;
            print!("{}", render(&value));
        }
    }
    Ok(())
}

fn render(value: &Value) -> String {
    let mut out = String::new();
    let files = value["files"].as_array().cloned().unwrap_or_default();
    if files.is_empty() {
        out.push_str("No project files found.\n");
    }
    for file in files {
        let state = match file["state"].as_str() {
            Some("untrusted") => "waiting for trust: trust it from the chooser or the Muxscope app",
            Some("invalid") => "invalid",
            _ => "trusted",
        };
        out.push_str(&format!(
            "{} ({}): {state}\n",
            file["folder"].as_str().unwrap_or_default(),
            file["project"].as_str().unwrap_or_default()
        ));
        if let Some(error) = file["error"].as_str() {
            out.push_str(&format!("  error: {error}\n"));
        }
        for agent in file["agents"].as_array().into_iter().flatten() {
            let state = match agent["state"].as_str().unwrap_or_default() {
                "untrusted" => "waiting for trust",
                "awaiting_approval" => "awaiting approval",
                other => other,
            };
            out.push_str(&format!(
                "  agent {}{}: {state}",
                agent["id"].as_str().unwrap_or_default(),
                agent["name"]
                    .as_str()
                    .map(|name| format!(" ({name})"))
                    .unwrap_or_default(),
            ));
            if let Some(reason) = agent["reason"].as_str() {
                out.push_str(&format!(", {reason}"));
            }
            out.push('\n');
        }
        let pending: Vec<&str> = file["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "schedule")
            .filter_map(|item| item["id"].as_str())
            .collect();
        for schedule in file["schedules"].as_array().into_iter().flatten() {
            let id = schedule["id"].as_str().unwrap_or_default();
            let waiting = if pending.contains(&id) {
                ": awaiting approval"
            } else {
                ""
            };
            out.push_str(&format!("  schedule {id}{waiting}\n"));
        }
        if !pending.is_empty()
            || file["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|a| a["state"] == "awaiting_approval")
        {
            out.push_str("  approve what it added from the chooser or the Muxscope app\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(temp.path()).unwrap().join("shop");
        fs::create_dir_all(folder.join("backend")).unwrap();
        (temp, folder)
    }

    #[test]
    fn a_file_without_a_project_takes_the_one_its_folder_is_known_as() {
        let (_temp, folder) = folder();
        let text = "[schedules.daily]\ncron = \"0 9 * * *\"\nprompt = \"Go\"\n";
        let known = check(&folder, text, None, Some("Shop Company")).unwrap();
        assert_eq!(known.project, "Shop Company");
        let unknown = check(&folder, text, None, None).unwrap();
        assert_eq!(
            unknown.project,
            folder.file_name().unwrap().to_str().unwrap()
        );
        let named = check(
            &folder,
            &format!("project = \"shop\"\n{text}"),
            None,
            Some("Shop Company"),
        );
        assert_eq!(named.unwrap().project, "shop");
        // Known as the Master's project, it declares nothing.
        assert!(check(&folder, text, Some("Shop Company"), Some("Shop Company")).is_err());
    }

    #[test]
    fn a_file_checks_its_agents_teams_and_schedules() {
        let (_temp, folder) = folder();
        let checked = check(
            &folder,
            r#"
[agents.lead]
name = "Lead"
provider = "claude"
brief = "Lead it"
[agents.backend]
provider = "codex"
manager = "lead"
cwd = "backend"
[agents.db]
provider = "omp"
manager = "backend"
[schedules.nightly]
cron = "0 3 * * *"
agent = "lead"
prompt = "Review"
[schedules.deps]
provider = "codex"
reuse = true
prompt = "Deps"
"#,
            None,
            None,
        )
        .unwrap();
        assert_eq!(checked.project, "shop");
        let ids: Vec<_> = checked.agents.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["lead", "backend", "db"], "managers first");
        assert!(checked.agents[0].manager && checked.agents[1].manager);
        assert!(!checked.agents[2].manager);
        assert!(checked.agents[1].cwd.ends_with("shop/backend"));
        let nightly = checked
            .schedules
            .iter()
            .find(|s| s.id.ends_with("-nightly"))
            .unwrap();
        assert!(nightly.id.starts_with(SCHEDULE_PREFIX));
        assert_eq!(nightly.provider, "claude");
        assert_eq!(nightly.tmux_session, "shop");
        assert_eq!(
            nightly.source.as_ref().unwrap().agent.as_deref(),
            Some("lead")
        );
        assert!(checked.schedules.iter().any(|s| s.reuse));
    }

    #[test]
    fn bad_files_say_why() {
        let (_temp, folder) = folder();
        for (text, why) in [
            ("[agents.a]\nbogus = 1", "unknown field"),
            ("[agents.A]", "a-z"),
            ("[agents.a]\nprovider = \"gemini\"", "cannot be declared"),
            ("[agents.a]\ncwd = \"..\"", "leaves the project folder"),
            ("[agents.a]\nmanager = \"b\"", "not an agent"),
            (
                "[agents.a]\nmanager = \"b\"\n[agents.b]\nmanager = \"a\"",
                "cycle",
            ),
            (
                "[schedules.s]\nprompt = \"x\"\nagent = \"nobody\"",
                "not an agent",
            ),
            (
                "[schedules.s]\nprompt = \"x\"\nnew = true\nreuse = true",
                "not both",
            ),
            (
                "[schedules.s]\nprompt = \"x\"\ncron = \"nope\"",
                "schedules.s",
            ),
        ] {
            let error = format!("{:#}", check(&folder, text, None, None).err().unwrap());
            assert!(error.contains(why), "{text}: {error}");
        }
        let error = format!(
            "{:#}",
            check(&folder, "", Some("shop"), None).err().unwrap()
        );
        assert!(error.contains("Master's project"), "{error}");
    }

    #[test]
    fn reading_refuses_links() {
        let (_temp, folder) = folder();
        assert!(read(&folder).unwrap().is_none());
        fs::write(folder.join("real.toml"), "").unwrap();
        std::os::unix::fs::symlink(folder.join("real.toml"), folder.join(FILE_NAME)).unwrap();
        assert!(format!("{:#}", read(&folder).unwrap_err()).contains("symbolic link"));
    }

    #[test]
    fn stores_are_private_and_trust_names_the_same_folder() {
        let (temp, folder) = folder();
        let dir = temp.path().join("state");
        let meta = fs::metadata(&folder).unwrap();
        let name = folder.to_str().unwrap().to_owned();
        update_in(&dir, TRUST, TRUST_LOCK, |trust: &mut Trust| {
            trust.folders.insert(
                name.clone(),
                Trusted {
                    dev: meta.dev(),
                    ino: meta.ino(),
                    trusted_ms: 1,
                    approved: items_in("[agents.a]\n[schedules.s]\nprompt = \"x\"\n"),
                },
            );
            Ok(())
        })
        .unwrap();
        let trust: Trust = load(&dir, TRUST).unwrap();
        assert!(trust.trusts(&name));
        assert!(trust.approves(&name, "agent", "a") && trust.approves(&name, "schedule", "s"));
        assert!(!trust.approves(&name, "agent", "s"), "kinds stay apart");
        assert!(items_in("not toml [").is_empty());
        fs::remove_dir_all(&folder).unwrap();
        fs::create_dir_all(&folder).unwrap();
        assert!(!trust.trusts(&name), "a folder made again is not trusted");
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(TRUST)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
