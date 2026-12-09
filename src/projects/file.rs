//! `vendetta.toml`, a project's file of always-running agents and schedules:
//! reading and checking it, the owner's trust in project folders, the
//! declared agents' bindings to their conversations, and what the worker's
//! reconciler last saw of each file. See `docs/project-file.md`.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub(crate) const MAX_FILE: u64 = 64 * 1024;
const MAX_AGENTS: usize = 32;
const MAX_SCHEDULES: usize = 64;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 100;
const MAX_BRIEF: usize = 32 * 1024;
const MAX_PROMPT: usize = 64 * 1024;
const MAX_TRUSTED: usize = 256;
const MAX_WORKFLOWS: usize = crate::workflows::resolve::MAX_APPLIED;
pub(super) const MAX_DECLARED: usize = 1024;
const MAX_STATE: u64 = 2 * 1024 * 1024;
/// By project id; a folder's trust of before is not read.
const TRUST: &str = "projects-trust.json";
const TRUST_LOCK: &str = "project-trust.lock";
const AGENTS: &str = "project-agents.json";
const AGENTS_LOCK: &str = "project-agents.lock";

// ---------------------------------------------------------------- the file

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    project: Option<String>,
    #[serde(default)]
    defaults: RawDefaults,
    #[serde(default)]
    agents: BTreeMap<String, RawAgent>,
    #[serde(default)]
    schedules: BTreeMap<String, RawSchedule>,
    /// Workflows installed in the owner's config, by name, for this project.
    #[serde(default)]
    workflows: Vec<String>,
}

/// What each agent takes unless it says otherwise.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDefaults {
    idle_stop: Option<bool>,
    idle_timeout: Option<String>,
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
    idle_stop: Option<bool>,
    idle_timeout: Option<String>,
    on: Option<super::placement::Selector>,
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
    /// With `agent`: the turn a run starts alerts nobody unless flagged.
    #[serde(default)]
    quiet: bool,
    prompt: String,
}

/// A checked file: what the reconciler applies.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Checked {
    pub(super) folder: String,
    pub(super) project: String,
    /// What the owner should know of how it reads, such as an ignored `project`.
    pub(super) note: Option<String>,
    /// Managers before their members.
    pub(super) agents: Vec<Agent>,
    pub(super) schedules: Vec<vendetta_scheduler::Schedule>,
    /// The workflows it names, in its order.
    pub(super) workflows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Agent {
    pub(super) id: String,
    pub(super) name: Option<String>,
    pub(super) provider: vendetta_protocol::ProviderId,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) cwd: String,
    pub(super) brief: Option<String>,
    pub(super) manager: bool,
    /// The declared agent whose team it is in.
    pub(super) managed_by: Option<String>,
    /// Seconds idle before it is stopped until something needs it; none
    /// keeps it always running.
    pub(super) idle_stop: Option<u64>,
    /// Where it may run (`placement.rs`); none: the project's default place.
    pub(super) on: Option<super::placement::Selector>,
    /// The named role of its workflow it takes, for a workflow's agent.
    pub(super) role: Option<String>,
}

/// How long an idle-stopping agent waits by default.
const IDLE_TIMEOUT: u64 = 6 * 60 * 60;

/// An idle timeout: days, hours, and minutes (`6h`, `1d12h`, `90m`), or
/// whole seconds (`30s`).
fn idle_timeout(what: &str, text: &str) -> Result<u64> {
    let text = text.trim();
    let seconds = match text.strip_suffix('s') {
        Some(seconds) if !seconds.is_empty() && seconds.bytes().all(|b| b.is_ascii_digit()) => {
            seconds.parse::<u64>().ok()
        }
        _ => crate::agents::auto_delete::duration_ms(text)
            .ok()
            .and_then(|ms| u64::try_from(ms / 1000).ok()),
    };
    seconds
        .filter(|seconds| (1..=366 * 24 * 60 * 60).contains(seconds))
        .with_context(|| {
            format!(
                "{what}: idle_timeout {text:?} is not a duration such as 6h, 90m, 1d12h, or 30s"
            )
        })
}

/// An agent's idle stop, its own settings over the file's defaults: off
/// unless one of them turns it on.
fn idle_stop(what: &str, agent: &RawAgent, defaults: &RawDefaults) -> Result<Option<u64>> {
    let timeout = |text: &Option<String>, what: &str| {
        text.as_deref()
            .map(|text| idle_timeout(what, text))
            .transpose()
    };
    let own = timeout(&agent.idle_timeout, what)?;
    let default = timeout(&defaults.idle_timeout, "defaults")?;
    ensure!(
        !(agent.idle_stop == Some(false) && own.is_some()),
        "{what}: idle_timeout needs idle_stop on; leave out idle_stop = false"
    );
    Ok(match agent.idle_stop {
        Some(false) => None,
        Some(true) => Some(own.or(default).unwrap_or(IDLE_TIMEOUT)),
        None if own.is_some() => own,
        None if defaults.idle_stop == Some(false) => None,
        None if defaults.idle_stop == Some(true) || default.is_some() => {
            Some(default.unwrap_or(IDLE_TIMEOUT))
        }
        None => None,
    })
}

impl Agent {
    /// What a binding keeps of it, to resume it while its file is gone or invalid.
    pub(super) fn spec(&self, project: &str) -> Spec {
        Spec {
            project: Some(project.to_owned()),
            name: self.name.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            manager: self.manager,
            managed_by: self.managed_by.clone(),
            idle_stop: self.idle_stop,
            role: self.role.clone(),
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
        vendetta_protocol::text_ok(text, limit),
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

/// A folder inside a sandbox's clone, given relative to it: checked by its
/// path alone, as the host never resolves one there; the sandbox's own
/// worker refuses one that is no folder when it starts an agent there.
fn inside_clone(folder: &Path, cwd: Option<&str>, what: &str) -> Result<String> {
    let relative = Path::new(cwd.unwrap_or("."));
    ensure!(
        !relative.is_absolute(),
        "{what}: cwd is relative to the project folder"
    );
    let mut resolved = folder.to_path_buf();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => resolved.push(part),
            std::path::Component::CurDir => {}
            _ => bail!("{what}: cwd {relative:?} leaves the project folder"),
        }
    }
    resolved
        .to_str()
        .map(str::to_owned)
        .context("cwd must be UTF-8")
}

/// That `cwd` is still in `folder` by its path, for a sandbox's clone, which
/// the host never resolves: the folder or one beneath it, with no `..`.
pub(super) fn inside_by_path(folder: &str, cwd: &str) -> Result<()> {
    let path = Path::new(cwd);
    ensure!(
        path.starts_with(folder)
            && path.components().all(|c| matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::RootDir
            )),
        "{cwd} is not inside the project folder {folder}"
    );
    Ok(())
}

/// The project a sandbox project's agents run in: always its sandbox's.
/// A `project` naming another is ignored, and the note says so: the same
/// file may also serve a host checkout.
fn in_sandbox(named: Option<&str>, sandbox: &str) -> (String, Option<String>) {
    let note = named.filter(|named| *named != sandbox).map(|named| {
        format!("project = {named:?} is ignored: a sandbox project's agents run in its sandbox, {sandbox}")
    });
    (sandbox.to_owned(), note)
}

/// That `cwd` is still a folder inside `folder`, as it was checked: a link
/// made since must not move a launch out of the project.
pub(super) fn still_inside(folder: &str, cwd: &str) -> Result<()> {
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

/// The provider a declared agent or schedule names, one Vendetta resumes.
fn resumable_provider(what: &str, name: Option<&str>) -> Result<vendetta_protocol::ProviderId> {
    let provider = match name {
        Some(name) => name
            .parse::<vendetta_protocol::ProviderId>()
            .with_context(|| format!("{what}: unknown provider {name:?}"))?,
        None => crate::agents::harnesses::default_provider()?,
    };
    ensure!(
        crate::agents::harness::capabilities(&provider).transcripts,
        "{what}: {provider} cannot be declared; use one Vendetta resumes: {}",
        crate::agents::harness::registry::launchable()
            .filter(|harness| harness.capabilities.transcripts)
            .map(|harness| harness.id().as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(provider)
}

/// Checks a file's text, as found in `folder` (canonical). `master` is the
/// Master's project, whose folder may declare nothing. `found` is the project
/// the folder is known as, its name when the file names none.
pub(super) fn check(
    folder: &Path,
    text: &str,
    master: Option<&str>,
    found: Option<&str>,
) -> Result<Checked> {
    let raw: Raw = toml::from_str(text).map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    check_raw(folder, raw, master, found)
}

fn check_raw(
    folder: &Path,
    raw: Raw,
    master: Option<&str>,
    found: Option<&str>,
) -> Result<Checked> {
    let folder_text = folder
        .to_str()
        .context("The project folder must be UTF-8")?;
    let raw_project = raw.project.clone();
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
    // A sandbox project's file is its sandbox's: what it declares runs
    // there. A person's are theirs, as their agents run only in sandboxes.
    let link = crate::people::sandboxes::project_file::sandbox_of(folder_text);
    let sandbox = link.as_ref().map(|link| link.sandbox.name.clone());
    // An agent naming no harness takes the one a launch there would: in a
    // sandbox, its image's.
    let unnamed = link.as_ref().and_then(|link| {
        let default = crate::agents::harnesses::default_provider()
            .map(|provider| provider.to_string())
            .unwrap_or_default();
        link.sandbox_provider(&default)
    });
    let (project, note) = match &sandbox {
        Some(sandbox) => in_sandbox(raw_project.as_deref(), sandbox),
        None => {
            crate::people::person::refuse_host("a project file's team")?;
            crate::people::sandboxes::refuse_clone(folder_text)?;
            (project, None)
        }
    };
    ensure!(
        master.is_none_or(|master| master != project),
        "{project} is Vendetta's own project; a file there declares no agents or schedules"
    );
    // The host never resolves a path in a sandbox's clone.
    let inside = |folder: &Path, cwd: Option<&str>, what: &str| match sandbox {
        Some(_) => inside_clone(folder, cwd, what),
        None => inside(folder, cwd, what),
    };
    ensure!(
        raw.agents.len() <= MAX_AGENTS,
        "At most {MAX_AGENTS} agents"
    );
    ensure!(
        !(raw.defaults.idle_stop == Some(false) && raw.defaults.idle_timeout.is_some()),
        "defaults: idle_timeout needs idle_stop on; leave out idle_stop = false"
    );
    let mut note = note;
    ensure!(
        raw.schedules.len() <= MAX_SCHEDULES,
        "At most {MAX_SCHEDULES} schedules"
    );
    let mut agents = Vec::new();
    for (id, agent) in &raw.agents {
        check_id("Agent", id)?;
        let what = format!("agents.{id}");
        // In a sandbox that has not said what it runs, never the worker's
        // default: the file waits, its agents as recorded, until it has.
        ensure!(
            agent.provider.is_some() || link.is_none() || unnamed.is_some(),
            "{what} names no provider, and its sandbox has not said what it runs yet"
        );
        let provider = resumable_provider(&what, agent.provider.as_deref().or(unnamed.as_deref()))?;
        if let Some(name) = &agent.name {
            check_text(&format!("{what}.name"), name, MAX_NAME)?;
            ensure!(!name.contains('\n'), "{what}.name is one line");
        }
        if let Some(brief) = &agent.brief {
            check_text(&format!("{what}.brief"), brief, MAX_BRIEF)?;
        }
        let choice = crate::agents::harnesses::Choice {
            model: agent.model.clone(),
            effort: agent.effort.clone(),
        };
        crate::agents::harnesses::arguments(&provider, &choice).with_context(|| what.clone())?;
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
            idle_stop: idle_stop(&what, agent, &raw.defaults)?,
            on: match &agent.on {
                Some(on) => {
                    on.check(&what)?;
                    Some(on.clone())
                }
                None => None,
            },
            role: None,
        });
    }
    // A sandbox's agents run on there: nothing stops them idle yet.
    if sandbox.is_some() && agents.iter().any(|agent| agent.idle_stop.is_some()) {
        for agent in &mut agents {
            agent.idle_stop = None;
        }
        let ignored = "idle_stop is ignored: a sandbox project's agents keep running";
        note = Some(match note {
            Some(note) => format!("{note}; {ignored}"),
            None => ignored.to_owned(),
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

    let mut workflows: Vec<String> = Vec::new();
    for name in &raw.workflows {
        ensure!(
            crate::workflows::manifest::valid_name(name),
            "workflows: {name:?} is not a workflow name (lowercase letters, digits, and hyphens, up to 40)"
        );
        ensure!(
            !workflows.contains(name),
            "workflows: {name} is named twice"
        );
        workflows.push(name.clone());
    }
    ensure!(
        workflows.len() <= MAX_WORKFLOWS,
        "workflows: at most {MAX_WORKFLOWS}"
    );

    let mut schedules = Vec::new();
    for (id, schedule) in &raw.schedules {
        check_id("Schedule", id)?;
        let what = format!("schedules.{id}");
        check_text(&format!("{what}.prompt"), &schedule.prompt, MAX_PROMPT)?;
        ensure!(
            !schedule.quiet || schedule.agent.is_some(),
            "{what}.quiet is for a schedule that prompts a declared agent"
        );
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
                (agent.provider.clone(), agent.cwd.clone(), false)
            }
            None => {
                ensure!(
                    !(schedule.new && schedule.reuse),
                    "{what}: choose new or reuse, not both"
                );
                let provider = match schedule.provider.as_deref() {
                    Some(name) => crate::agents::harness::registry::get(name)
                        .filter(|harness| harness.capabilities.launchable)
                        .map(|harness| harness.id().clone())
                        .with_context(|| format!("{what}: unsupported provider {name:?}"))?,
                    None => crate::agents::harnesses::default_provider()?,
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
            .map(vendetta_scheduler::normalize_at)
            .transpose()
            .with_context(|| format!("{what}.at"))?;
        let record = vendetta_scheduler::Schedule {
            id: vendetta_scheduler::schedule_id(folder_text, id),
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
            source: Some(vendetta_scheduler::Source {
                kind: "file".into(),
                folder: folder_text.to_owned(),
                id: id.clone(),
                agent: schedule.agent.clone(),
                quiet: schedule.quiet,
            }),
            plugin: None,
            placement: None,
        };
        vendetta_scheduler::validate(&record).with_context(|| what.clone())?;
        schedules.push(record);
    }
    Ok(Checked {
        folder: folder_text.to_owned(),
        project,
        note,
        agents,
        schedules,
        workflows,
    })
}

// ------------------------------------------------- a workflow's declarations

/// A workflow's `[agents]` or `[schedules]`, by id, as its manifest has them.
pub(crate) type Tables = BTreeMap<String, toml::Table>;

/// Its agents with the `role` each names taken out, so the rest reads as a
/// project file's.
fn without_roles(agents: &Tables) -> Result<(toml::Table, BTreeMap<String, String>)> {
    let mut rest = toml::Table::new();
    let mut roles = BTreeMap::new();
    for (id, table) in agents {
        let mut table = table.clone();
        if let Some(role) = table.remove("role") {
            let toml::Value::String(role) = role else {
                bail!("agents.{id}.role names one of the workflow's roles");
            };
            roles.insert(id.clone(), role);
        }
        rest.insert(id.clone(), toml::Value::Table(table));
    }
    Ok((rest, roles))
}

fn raw_of(agents: toml::Table, schedules: &Tables) -> Result<Raw> {
    let schedules: toml::Table = schedules
        .iter()
        .map(|(id, table)| (id.clone(), toml::Value::Table(table.clone())))
        .collect();
    let mut table = toml::Table::new();
    table.insert("agents".into(), toml::Value::Table(agents));
    table.insert("schedules".into(), toml::Value::Table(schedules));
    toml::Value::Table(table)
        .try_into::<Raw>()
        .map_err(|error| anyhow::anyhow!("{}", error.message()))
}

/// A workflow's agents and schedules as written, with no project at hand:
/// what a project file's checks need no folder for. `roles` are its named
/// roles; the rest is checked in each project it applies in.
pub(crate) fn check_declared(agents: &Tables, schedules: &Tables, roles: &[&str]) -> Result<()> {
    let (rest, named) = without_roles(agents)?;
    for (id, role) in &named {
        ensure!(
            roles.contains(&role.as_str()),
            "agents.{id}.role: {role:?} is not one of the workflow's [roles]"
        );
    }
    let raw = raw_of(rest, schedules)?;
    ensure!(
        raw.agents.len() <= MAX_AGENTS,
        "At most {MAX_AGENTS} agents"
    );
    ensure!(
        raw.schedules.len() <= MAX_SCHEDULES,
        "At most {MAX_SCHEDULES} schedules"
    );
    for (id, agent) in &raw.agents {
        check_id("Agent", id)?;
        let what = format!("agents.{id}");
        if let Some(name) = &agent.provider {
            name.parse::<vendetta_protocol::ProviderId>()
                .with_context(|| format!("{what}: unknown provider {name:?}"))?;
        }
        if let Some(name) = &agent.name {
            check_text(&format!("{what}.name"), name, MAX_NAME)?;
            ensure!(!name.contains('\n'), "{what}.name is one line");
        }
        if let Some(brief) = &agent.brief {
            check_text(&format!("{what}.brief"), brief, MAX_BRIEF)?;
        }
        inside_clone(Path::new("/"), agent.cwd.as_deref(), &what)?;
        idle_stop(&what, agent, &raw.defaults)?;
        if let Some(RawManager::Of(of)) = &agent.manager {
            ensure!(
                raw.agents.contains_key(of) && of != id,
                "{what}.manager names {of:?}, which is not another of the workflow's agents"
            );
        }
        if let Some(on) = &agent.on {
            on.check(&what)?;
        }
    }
    for (id, schedule) in &raw.schedules {
        check_id("Schedule", id)?;
        let what = format!("schedules.{id}");
        check_text(&format!("{what}.prompt"), &schedule.prompt, MAX_PROMPT)?;
        if let Some(name) = &schedule.agent {
            ensure!(
                raw.agents.contains_key(name),
                "{what}.agent names {name:?}, which is not one of the workflow's agents"
            );
        }
        ensure!(
            !schedule.quiet || schedule.agent.is_some(),
            "{what}.quiet is for a schedule that prompts one of the workflow's agents"
        );
        ensure!(
            !(schedule.new && schedule.reuse),
            "{what}: choose new or reuse, not both"
        );
        inside_clone(Path::new("/"), schedule.cwd.as_deref(), &what)?;
        if schedule.cron.is_some() || schedule.at.is_some() {
            vendetta_scheduler::preview(
                schedule.cron.as_deref(),
                schedule.at.as_deref(),
                schedule.timezone.as_deref(),
            )
            .with_context(|| what.clone())?;
        } else {
            ensure!(
                schedule.timezone.is_none(),
                "{what}: a time zone applies only to cron schedules"
            );
        }
    }
    Ok(())
}

/// What workflow `name` declares, checked in the project of `folder` as its
/// file would be, its ids as `NAME.ID`. `project` is the project the file
/// checked as.
pub(super) fn check_workflow(
    folder: &Path,
    project: &str,
    master: Option<&str>,
    name: &str,
    agents: &Tables,
    schedules: &Tables,
) -> Result<(Vec<Agent>, Vec<vendetta_scheduler::Schedule>)> {
    let (rest, roles) = without_roles(agents)?;
    let raw = raw_of(rest, schedules)?;
    let checked = check_raw(folder, raw, master, Some(project))?;
    let named = |id: &str| format!("{name}.{id}");
    let agents = checked
        .agents
        .into_iter()
        .map(|mut agent| {
            agent.role = roles.get(&agent.id).cloned();
            agent.id = named(&agent.id);
            agent.managed_by = agent.managed_by.as_deref().map(named);
            agent
        })
        .collect();
    let schedules = checked
        .schedules
        .into_iter()
        .map(|mut schedule| {
            if let Some(source) = schedule.source.as_mut() {
                source.id = named(&source.id);
                source.agent = source.agent.as_deref().map(named);
                schedule.id = vendetta_scheduler::schedule_id(&source.folder, &source.id);
            }
            schedule
        })
        .collect();
    Ok((agents, schedules))
}

/// Whether a declared id is a workflow's, `NAME.ID`: its project's trust
/// is all it needs.
pub(super) fn from_workflow(id: &str) -> bool {
    id.contains('.')
}

/// The schedules a trigger's `workflow:NAME/ID` names: that workflow's
/// schedule in each trusted project it applies in, or with `@PROJECT`, in
/// that one. None: `target` is a schedule's own id.
pub(crate) fn workflow_schedules(target: &str) -> Result<Option<Vec<String>>> {
    let Some(rest) = target.strip_prefix("workflow:") else {
        return Ok(None);
    };
    let (named, project) = match rest.split_once('@') {
        Some((named, project)) => (named, Some(project)),
        None => (rest, None),
    };
    let (workflow, id) = named
        .split_once('/')
        .filter(|(workflow, id)| !workflow.is_empty() && !id.is_empty())
        .context("Name it workflow:NAME/ID, or workflow:NAME/ID@PROJECT")?;
    let wanted = format!("{workflow}.{id}");
    let trust = trust()?;
    let ids: Vec<String> = vendetta_scheduler::records()?
        .into_iter()
        .filter_map(|record| {
            let source = record.schedule.source.as_ref()?;
            let in_project = |project: &str| {
                record.schedule.tmux_session == project
                    || project_key(&source.folder)
                        .and_then(|key| crate::projects::registry::name_of(&key))
                        .is_some_and(|name| name == project)
            };
            (source.kind == "file"
                && source.id == wanted
                && trust.trusts(&source.folder)
                && project.is_none_or(in_project))
            .then(|| record.schedule.id.clone())
        })
        .collect();
    ensure!(
        !ids.is_empty(),
        "No trusted project has workflow {workflow}'s schedule {id}{}",
        project
            .map(|project| format!(" in {project}"))
            .unwrap_or_default()
    );
    Ok(Some(ids))
}

/// Checks a `vendetta.toml` as an agent just wrote it, in its working copy,
/// as the worker checks one it reads from the default branch: why not, when
/// it does not check. Trust, which only the owner gives, is not looked at.
pub(crate) fn check_written(path: &Path, master: Option<&str>) -> Result<Option<String>> {
    use std::io::Read;
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|name| name == "vendetta.toml"),
        "Name an absolute path to a vendetta.toml"
    );
    let metadata = std::fs::symlink_metadata(path).context("The file is not there")?;
    ensure!(
        metadata.is_file(),
        "{} is not a regular file",
        path.display()
    );
    if metadata.len() > MAX_FILE {
        return Ok(Some(format!("it is larger than {} KiB", MAX_FILE / 1024)));
    }
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .context("The file is not UTF-8 text")?;
    let folder = path
        .parent()
        .context("The file has no folder")?
        .canonicalize()
        .context("The file's folder is not there")?;
    Ok(check(&folder, &text, master, None)
        .err()
        .map(|error| format!("{error:#}")))
}

/// What a project's `vendetta.toml` holds on its default branch, as last
/// fetched (`branch.rs`): `None` when the branch has none, or no branch was
/// fetched yet. `folder` is a checkout of the repository.
pub(super) fn read(folder: &Path) -> Result<Option<String>> {
    Ok(super::branch::read(folder)?.1.text)
}

/// A project root's file: a sandbox project's from the repository its
/// clone was made from, on this host, whose default branch it shares;
/// the host never opens the clone.
pub(super) fn read_folder(folder: &str) -> Result<Option<String>> {
    read(&repository_of(folder))
}

/// The repository a project root's file is read from: a sandbox project's
/// own repository on this host, else the root itself.
pub(super) fn repository_of(folder: &str) -> PathBuf {
    match crate::people::sandboxes::project_file::sandbox_of(folder) {
        Some(link) => link.sandbox.repo.clone(),
        None => PathBuf::from(folder),
    }
}

/// How long a root's project id is reused before its repository is read again.
const KEY_FRESH: std::time::Duration = std::time::Duration::from_secs(30);
/// Each root's project id, and when it was read.
type Keys = HashMap<String, (Option<String>, std::time::Duration)>;
static KEYS: Mutex<Option<Keys>> = Mutex::new(None);

/// The project id a root's trust is kept by: its repository's
/// (`identity.rs`), a sandbox's clone its sandbox's own; `None` outside any
/// repository.
pub(super) fn project_key(folder: &str) -> Option<String> {
    let mut keys = KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let keys = keys.get_or_insert_with(HashMap::new);
    // Called for every root and declaration of every pass: a coarse clock,
    // as a precise one may be a system call each time.
    let now = vendetta_protocol::coarse_now();
    if let Some((key, at)) = keys.get(folder)
        && now.saturating_sub(*at) < KEY_FRESH
    {
        return key.clone();
    }
    // A sandbox's clone is its own project, apart from a checkout of the
    // same repository here (`sandboxes::places::own_id`).
    let own = crate::people::sandboxes::project_file::sandbox_of(folder)
        .and_then(|link| crate::people::sandboxes::places::own_id(&link.sandbox));
    let key = own.or_else(|| {
        super::identity::root(&repository_of(folder)).map(|root| {
            crate::people::sandboxes::places::own_id_of_repository(&root.main_top()).unwrap_or_else(
                || super::identity::id(&root, vendetta_protocol::rpc::projects::HOST),
            )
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
        !crate::people::sandboxes::inside::inside(),
        "sandbox_unsupported: a sandbox project's vendetta.toml is trusted and run from its host, from the chooser or the Vendetta app"
    );
    Ok(())
}

/// The root of the project `cwd` is in: its repository's main checkout,
/// whichever worktree `cwd` is in. A folder in no repository has none.
pub(super) fn root_of(cwd: &Path) -> Option<PathBuf> {
    let root = super::identity::root(cwd)?;
    let main = root.main_top();
    // A bare repository's worktrees have no main checkout to run in.
    if !main.join(".git").exists() {
        return None;
    }
    fs::canonicalize(main).ok().filter(|path| path.is_dir())
}

// ---------------------------------------------------------- private stores

fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

fn load<T: serde::de::DeserializeOwned + Default>(dir: &Path, name: &str) -> Result<T> {
    vendetta_protocol::load_state(
        dir,
        name,
        MAX_STATE,
        format!("{name} exceeds its size limit"),
        format!("Invalid {name}"),
    )
}

fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let raw = serde_json::to_vec(value)?;
    ensure!(
        raw.len() as u64 <= MAX_STATE,
        "{name} exceeds its size limit"
    );
    let temporary = format!(".{}.{name}.tmp", vendetta_protocol::process::uuid()?);
    vendetta_protocol::write_state(dir, name, &temporary, &raw)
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
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, lock, true)?;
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
pub(super) struct Trust {
    /// By project id (`identity.rs`).
    #[serde(default)]
    pub(super) projects: BTreeMap<String, Trusted>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trusted {
    pub(super) trusted_ms: i64,
    /// What the owner approved in the project's file, as `agent:ID`,
    /// `schedule:ID`, and `workflow:NAME`: everything in it when they trusted it, then each id
    /// added since. An id leaving the file leaves this too.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) approved: BTreeSet<String>,
    /// Each approved item's content as last approved or applied, by its
    /// digest ([`versions_in`]): in a shared sandbox project, a changed
    /// one waits for the owner's approval of that version.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) versions: BTreeMap<String, String>,
}

/// An approval's key: `agent:ID`, `schedule:ID`, or `workflow:NAME`.
pub(super) fn item(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

impl Trust {
    fn entry(&self, folder: &str) -> Option<&Trusted> {
        self.projects.get(&project_key(folder)?)
    }

    /// Whether the project of root `folder` is trusted.
    pub(super) fn trusts(&self, folder: &str) -> bool {
        self.entry(folder).is_some()
    }

    /// Whether the owner approved `kind` `id` in the trusted project of `folder`.
    /// Whether the owner approved `id` in `folder`'s file; a workflow's
    /// agent or schedule needs only the project's trust.
    pub(super) fn approves(&self, folder: &str, kind: &str, id: &str) -> bool {
        self.entry(folder).is_some_and(|trusted| {
            (kind != "workflow" && from_workflow(id)) || trusted.approved.contains(&item(kind, id))
        })
    }

    /// The version of `item` last approved or applied in `folder`'s project.
    pub(super) fn version(&self, folder: &str, item: &str) -> Option<&str> {
        self.entry(folder)
            .and_then(|trusted| trusted.versions.get(item))
            .map(String::as_str)
    }
}

/// Each agent's and schedule's content in a file's text, by approval key:
/// a digest of its table, so any change to one shows. Empty for text that
/// does not parse.
pub(super) fn versions_in(text: &str) -> BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    let Ok(table) = text.parse::<toml::Table>() else {
        return BTreeMap::new();
    };
    let mut versions = BTreeMap::new();
    for (section, kind) in [("agents", "agent"), ("schedules", "schedule")] {
        for (id, value) in table
            .get(section)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
        {
            let digest = format!("{:x}", Sha256::digest(value.to_string().as_bytes()));
            versions.insert(item(kind, id), digest[..16].to_owned());
        }
    }
    versions
}

/// Records `versions` as the approved ones of `items` in a trusted folder.
pub(super) fn approve_versions(
    folder: &str,
    versions: &BTreeMap<String, String>,
    items: impl Fn(&str) -> bool,
) -> Result<()> {
    let Some(key) = project_key(folder) else {
        return Ok(());
    };
    change_trust(&key.clone(), false, |store: &mut Trust| {
        if let Some(entry) = store.projects.get_mut(&key) {
            for (item, version) in versions.iter().filter(|(item, _)| items(item)) {
                entry.versions.insert(item.clone(), version.clone());
            }
        }
        Ok(())
    })
}

/// The agent and schedule ids and workflow names a file's text names,
/// valid or not, as approval keys.
pub(super) fn items_in(text: &str) -> BTreeSet<String> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return BTreeSet::new();
    };
    let mut items = BTreeSet::new();
    for (section, kind) in [("agents", "agent"), ("schedules", "schedule")] {
        if let Some(entries) = table.get(section).and_then(toml::Value::as_table) {
            items.extend(entries.keys().map(|id| item(kind, id)));
        }
    }
    items.extend(
        table
            .get("workflows")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(|name| item("workflow", name)),
    );
    items
}

pub(super) fn trust() -> Result<Trust> {
    load(&directory(), TRUST)
}

/// The trust as the coordinator keeps it (#39): each project's entry by id.
pub(super) fn trust_shared() -> Result<serde_json::Map<String, Value>> {
    Ok(trust()?
        .projects
        .into_iter()
        .filter_map(|(id, trusted)| Some((id, serde_json::to_value(trusted).ok()?)))
        .collect())
}

/// Keeps the coordinator's trust in place of this worker's copy; an entry
/// that does not read is left out. Whether it changed.
pub(super) fn adopt_trust(shared: serde_json::Map<String, Value>) -> Result<bool> {
    let projects: BTreeMap<String, Trusted> = shared
        .into_iter()
        .filter_map(|(id, trusted)| Some((id, serde_json::from_value(trusted).ok()?)))
        .take(MAX_TRUSTED)
        .collect();
    update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
        let changed = store.projects != projects;
        store.projects = projects;
        Ok(changed)
    })
}

/// Changes project `key`'s trust here, then, while coordinated, at the
/// coordinator, which tells the other workers. An owner's change is refused
/// while it cannot be reached; the worker's own (approvals kept with the
/// file) stays here until the next sync brings the coordinator's back.
fn change_trust<T>(
    key: &str,
    owner: bool,
    change: impl FnOnce(&mut Trust) -> Result<T>,
) -> Result<T> {
    let store = crate::projects::registry::store();
    if owner {
        store.writable()?;
    }
    let mut before = None;
    let mut after = None;
    let result = update_in(&directory(), TRUST, TRUST_LOCK, |trust: &mut Trust| {
        before = trust.projects.get(key).cloned();
        let result = change(trust)?;
        after = trust.projects.get(key).cloned();
        Ok(result)
    })?;
    if before != after && crate::worker::coordinator::enrolled() {
        let request = vendetta_protocol::rpc::coordinator::ProjectsTrust {
            id: key.to_owned(),
            trusted: after.map(serde_json::to_value).transpose()?,
        };
        match crate::worker::fleet::coordinator_call(
            "projects_trust",
            serde_json::to_value(request)?,
        ) {
            Ok(_) => {}
            Err(error) if owner => return Err(error),
            Err(error) => eprintln!("Project files: trust of {key} not sent: {error:#}"),
        }
    }
    Ok(result)
}

/// The canonical folder a path names.
pub(super) fn canonical(path: &str) -> Result<String> {
    let path = Path::new(path);
    ensure!(
        path.is_absolute(),
        "Give the project folder's absolute path"
    );
    let resolved = fs::canonicalize(path).ok().filter(|path| path.is_dir());
    // A sandbox's clone on a box is no folder here; its root is its path.
    let resolved = match resolved {
        Some(resolved) => resolved,
        None if path.to_str().is_some_and(|folder| {
            crate::people::sandboxes::project_file::sandbox_of(folder).is_some()
        }) =>
        {
            path.to_path_buf()
        }
        None => anyhow::bail!("{} is not a folder", path.display()),
    };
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
pub(super) fn content_hash(text: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    text.map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
        .unwrap_or_default()
}

/// Refuses, with `changed`, a decision about a file that is no longer what
/// the owner was shown, and one about a file that does not check, whose
/// listing could not show what it runs; returns its text.
fn as_shown(folder: &str, shown: &str, master: Option<&str>) -> Result<Option<String>> {
    let text = read_folder(folder)?;
    ensure!(
        content_hash(text.as_deref()) == shown,
        "changed: {folder}'s vendetta.toml changed since it was shown; look at it again"
    );
    if let Some(text) = text.as_deref().filter(|text| !text.trim().is_empty()) {
        // As the worker checked it: by the project the folder is known as.
        let known_as = files()
            .into_iter()
            .find(|file| file.folder == folder)
            .map(|file| file.checked_as);
        check(Path::new(folder), text, master, known_as.as_deref()).map_err(|error| {
            anyhow::anyhow!(
                "{folder}'s vendetta.toml does not check, so nothing in it can be trusted or approved: {error:#}"
            )
        })?;
    }
    Ok(text)
}

pub(crate) fn set_trust(
    folder: &str,
    project_id: Option<&str>,
    trusted: bool,
    shown: Option<&str>,
    master: Option<&str>,
) -> Result<TrustAnswer> {
    refuse_inside()?;
    // Untrusted by its id alone once no checkout of it is left.
    if !trusted && folder.is_empty() {
        let key = project_id.context("trust_project takes a folder or a project_id")?;
        change_trust(key, true, |store: &mut Trust| {
            store.projects.remove(key);
            Ok(())
        })?;
        return Ok(TrustAnswer {
            folder: None,
            id: key.to_owned(),
            trusted: false,
        });
    }
    let folder = canonical(folder)?;
    let key = keyed(&folder)?;
    ensure!(
        project_id.is_none_or(|id| id == key),
        "{folder} is not a checkout of {}",
        project_id.unwrap_or_default()
    );
    if !trusted {
        change_trust(&key, true, |store: &mut Trust| {
            store.projects.remove(&key);
            Ok(())
        })?;
        return Ok(TrustAnswer {
            folder: Some(folder),
            id: key,
            trusted: false,
        });
    }
    // What trusting approves is the file the owner was shown.
    let shown = shown.context("Trusting a project takes the hash of the file you were shown")?;
    let text = as_shown(&folder, shown, master)?;
    let approved = text.as_deref().map(items_in).unwrap_or_default();
    let versions = text.as_deref().map(versions_in).unwrap_or_default();
    change_trust(&key, true, |store: &mut Trust| {
        if store.projects.contains_key(&key) {
            return Ok(());
        }
        ensure!(
            store.projects.len() < MAX_TRUSTED,
            "At most {MAX_TRUSTED} trusted projects"
        );
        store.projects.insert(
            key.clone(),
            Trusted {
                trusted_ms: chrono::Utc::now().timestamp_millis(),
                approved: approved.clone(),
                versions: versions.clone(),
            },
        );
        Ok(())
    })?;
    Ok(TrustAnswer {
        folder: Some(folder),
        id: key,
        trusted: true,
    })
}

/// The project id a root's trust is kept by, or why it has none.
fn keyed(folder: &str) -> Result<String> {
    project_key(folder).with_context(|| {
        format!("{folder} is in no git repository: a project file is read from its default branch")
    })
}

/// The owner approves an agent, schedule, or workflow added to a trusted
/// folder's file.
pub(crate) fn approve(
    folder: &str,
    kind: &str,
    id: &str,
    shown: &str,
    master: Option<&str>,
) -> Result<Approved> {
    refuse_inside()?;
    ensure!(
        matches!(kind, "agent" | "schedule" | "workflow"),
        "Approve an agent, a schedule, or a workflow"
    );
    match kind {
        "workflow" => ensure!(
            crate::workflows::manifest::valid_name(id),
            "{id:?} is not a workflow name"
        ),
        "agent" => check_id("Agent", id)?,
        _ => check_id("Schedule", id)?,
    }
    let folder = canonical(folder)?;
    let text = as_shown(&folder, shown, master)?.unwrap_or_default();
    ensure!(
        items_in(&text).contains(&item(kind, id)),
        "{folder}'s vendetta.toml has no {kind} {id}"
    );
    let key = keyed(&folder)?;
    change_trust(&key, true, |store: &mut Trust| {
        let entry = store
            .projects
            .get_mut(&key)
            .with_context(|| format!("{folder}'s project is not trusted"))?;
        ensure!(
            entry.approved.len() < 4 * (MAX_AGENTS + MAX_SCHEDULES + MAX_WORKFLOWS),
            "Too many approvals"
        );
        entry.approved.insert(item(kind, id));
        // This version of it: in a shared sandbox project, approving a
        // changed one is how it applies.
        if let Some(version) = versions_in(&text).remove(&item(kind, id)) {
            entry.versions.insert(item(kind, id), version);
        }
        Ok(())
    })?;
    bump();
    Ok(Approved {
        folder,
        kind: kind.to_owned(),
        id: id.to_owned(),
        approved: true,
    })
}

/// Keeps only the approvals `present` in a trusted folder's valid file: an id
/// that left it needs approval again to come back.
pub(super) fn keep_approvals(folder: &str, present: &BTreeSet<String>) -> Result<()> {
    let Some(key) = project_key(folder) else {
        return Ok(());
    };
    change_trust(&key.clone(), false, |store: &mut Trust| {
        if let Some(entry) = store.projects.get_mut(&key) {
            entry.approved.retain(|item| present.contains(item));
            entry.versions.retain(|item, _| present.contains(item));
        }
        Ok(())
    })
}

// ------------------------------------------------------- declared agents

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Store {
    #[serde(default)]
    pub(crate) agents: Vec<Declared>,
}

/// One declared agent's binding to its conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declared {
    pub(crate) folder: String,
    pub(crate) id: String,
    pub(crate) provider: String,
    pub(super) cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) paused: bool,
    /// Stopped while idle: it starts again when something needs it, not
    /// on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) idle_stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failed: Option<Failure>,
    /// Left running unmanaged after its provider or folder changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) superseded: bool,
    /// Its folder is no longer trusted: it runs on unmanaged until trusted again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) untrusted: bool,
    /// A start in flight: its outcome is unknown until it clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) starting: Option<i64>,
    /// Where it runs, and the checkout `cwd` is in there; none from before
    /// agents were placed, in `folder`, or while no place matches its `on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) place: Option<super::placement::Placed>,
    pub(super) spec: Spec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Failure {
    pub(super) reason: String,
    pub(super) at_ms: i64,
    /// What happened, for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<String>,
}

impl Failure {
    pub(super) fn new(reason: &str, detail: Option<String>) -> Self {
        Self {
            reason: reason.into(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            detail: detail.map(|detail| detail.chars().take(300).collect()),
        }
    }

    /// The reason, with what happened.
    pub(super) fn shown(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}: {detail}", self.reason),
            None => self.reason.clone(),
        }
    }
}

/// What the last checked file said, but its brief.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Spec {
    /// The project its Agents window is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) manager: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) managed_by: Option<String>,
    /// Seconds idle before it stops until needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) idle_stop: Option<u64>,
    /// Its workflow's named role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) role: Option<String>,
}

impl Declared {
    /// The agent as its binding last recorded it, without its brief, and its
    /// project: what resumes it while its file is gone or invalid.
    pub(super) fn recorded(&self) -> Option<(Agent, String)> {
        let provider = crate::agents::harness::registry::get(&self.provider)?
            .id()
            .clone();
        let project = self
            .spec
            .project
            .clone()
            .unwrap_or_else(|| crate::agents::discovery::project(&self.folder));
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
                idle_stop: self.spec.idle_stop,
                on: None,
                role: self.spec.role.clone(),
            },
            project,
        ))
    }

    /// The checkout it runs in: its place's, else its file's root.
    pub(crate) fn root(&self) -> &str {
        self.place
            .as_ref()
            .map_or(self.folder.as_str(), |placed| placed.root.as_str())
    }

    /// Its key in teams, mutes, and names: the conversation's, else the process's.
    pub(super) fn key(&self) -> Option<&str> {
        self.conversation_key
            .as_deref()
            .or(self.process_key.as_deref())
    }

    /// Its recorded conversation's key, once its provider named it.
    pub(crate) fn conversation_key(&self) -> Option<&str> {
        self.conversation_key.as_deref()
    }

    pub(crate) fn names(&self, key: &str) -> bool {
        self.conversation_key.as_deref() == Some(key) || self.process_key.as_deref() == Some(key)
    }

    /// Managed: neither superseded nor left by an untrusted file.
    pub(crate) fn active(&self) -> bool {
        !self.superseded && !self.untrusted
    }

    /// Its recorded conversation and process keys.
    pub(crate) fn keys(&self) -> Vec<String> {
        [&self.conversation_key, &self.process_key]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

pub(crate) fn store() -> Result<Store> {
    load(&directory(), AGENTS)
}

/// The declared agents, reread only when their file changes; for listings.
pub(super) fn current() -> Result<std::sync::Arc<Store>, String> {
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

pub(super) fn update<T>(change: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    update_in(&directory(), AGENTS, AGENTS_LOCK, |store: &mut Store| {
        let result = change(store)?;
        ensure!(
            store.agents.len() <= MAX_DECLARED,
            "Too many declared agents"
        );
        Ok(result)
    })
}

/// Inside a sandbox: its own keys of the agents its host's project file
/// declares here, as the host last told it. In memory only: the host tells
/// it again often.
static SANDBOX_DECLARED: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);
/// The most keys a sandbox is told: two for each agent a file may declare.
const MAX_SANDBOX_DECLARED: usize = 2 * MAX_DECLARED;

/// Inside a sandbox, its host's word of which agents are declared, so this
/// worker refuses its agents what the host refuses them.
pub(crate) fn set_sandbox_declared(keys: Vec<String>) -> Result<()> {
    ensure!(
        crate::people::sandboxes::inside::inside(),
        "set_declared is only answered inside a sandbox"
    );
    ensure!(
        keys.len() <= MAX_SANDBOX_DECLARED && keys.iter().all(|key| key.len() <= 1024),
        "set_declared: at most {MAX_SANDBOX_DECLARED} keys"
    );
    *SANDBOX_DECLARED.lock().unwrap() = Some(keys.into_iter().collect());
    Ok(())
}

fn sandbox_declares(keys: &[&str]) -> bool {
    SANDBOX_DECLARED
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|declared| {
            keys.iter()
                .any(|key| !key.is_empty() && declared.contains(*key))
        })
}

/// Whether either key of an agent is a managed declared agent's: inside a
/// sandbox, one its host declares.
pub(crate) fn is_declared(conversation: &str, process: &str) -> bool {
    if sandbox_declares(&[conversation, process]) {
        return true;
    }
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

/// Its file lets it stop while idle: marked idle-stopped, so it is not
/// started again until something needs it. Returns the bindings this
/// marked, which `idle_unstop` takes back.
pub(crate) fn idle_stopping(keys: &[&str]) -> Result<Vec<(String, String)>> {
    update(|store| Ok(mark_idle_stopping(store, keys))).inspect(|marked| {
        if !marked.is_empty() {
            bump();
        }
    })
}

fn mark_idle_stopping(store: &mut Store, keys: &[&str]) -> Vec<(String, String)> {
    let mut marked = Vec::new();
    for agent in &mut store.agents {
        if agent.active()
            && agent.spec.idle_stop.is_some()
            && !agent.paused
            && agent.failed.is_none()
            && agent.starting.is_none()
            && keys.iter().any(|key| !key.is_empty() && agent.names(key))
        {
            agent.idle_stopped = true;
            marked.push((agent.folder.clone(), agent.id.clone()));
        }
    }
    marked
}

/// Takes back `idle_stopping`'s mark: the stop was refused, and it runs on.
pub(crate) fn idle_unstop(marked: &[(String, String)]) -> Result<()> {
    if marked.is_empty() {
        return Ok(());
    }
    update(|store| {
        for agent in &mut store.agents {
            if marked
                .iter()
                .any(|(folder, id)| agent.folder == *folder && agent.id == *id)
            {
                agent.idle_stopped = false;
            }
        }
        Ok(())
    })?;
    bump();
    Ok(())
}

/// Something needs an idle-stopped agent: a prompt resumes its
/// conversation. As the owner's resume, the start fence is set for it, but
/// nothing the owner decided clears: only an idle stop that is all that
/// keeps it from running. Returns the binding it claimed, or none when no
/// idle-stopped binding names `keys`.
pub(crate) fn claim_wake(keys: &[&str]) -> Result<Option<(String, String, i64)>> {
    update(|store| Ok(wake_in(store, keys, chrono::Utc::now().timestamp_millis()))).inspect(
        |claim| {
            if let Some((folder, id, _)) = claim {
                RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
                bump();
            }
        },
    )
}

fn wake_in(store: &mut Store, keys: &[&str], now: i64) -> Option<(String, String, i64)> {
    let agent = store.agents.iter_mut().find(|agent| {
        agent.active()
            && agent.idle_stopped
            && keys.iter().any(|key| !key.is_empty() && agent.names(key))
    })?;
    if agent.paused || agent.failed.is_some() || agent.starting.is_some() {
        return None;
    }
    agent.idle_stopped = false;
    agent.starting = Some(now);
    Some((agent.folder.clone(), agent.id.clone(), now))
}

/// Team updates held for an idle-stopped manager the relay wakes: the
/// reconciler starts it and gives them once it takes input. In memory: a
/// worker restart loses them.
pub(super) static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());
/// The most updates held for one agent; older ones give way.
pub(super) const MAX_HELD: usize = 16;

pub(super) struct Held {
    pub(super) folder: String,
    pub(super) id: String,
    /// When the first was held: given up on after a while.
    pub(super) since: std::time::Instant,
    pub(super) updates: Vec<String>,
}

/// A team update for `manager`, a declared agent that is idle-stopped or
/// starting again: held, and the agent woken, so it gets the update once it
/// takes input. False when no such binding names it.
pub(crate) fn hold_for_wake(manager: &str, text: &str) -> Result<bool> {
    let woken = update(|store| {
        let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.active()
                && agent.names(manager)
                && !agent.paused
                && agent.failed.is_none()
                && (agent.idle_stopped || agent.starting.is_some())
        }) else {
            return Ok(None);
        };
        agent.idle_stopped = false;
        Ok(Some((agent.folder.clone(), agent.id.clone())))
    })?;
    let Some((folder, id)) = woken else {
        return Ok(false);
    };
    RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
    let mut held = HELD.lock().unwrap();
    match held
        .iter_mut()
        .find(|held| held.folder == folder && held.id == id)
    {
        Some(held) => {
            if held.updates.len() >= MAX_HELD {
                held.updates.remove(0);
            }
            held.updates.push(text.to_owned());
        }
        None => held.push(Held {
            folder,
            id,
            since: std::time::Instant::now(),
            updates: vec![text.to_owned()],
        }),
    }
    drop(held);
    bump();
    Ok(true)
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
                agent.idle_stopped = false;
                agent.conversation_key = None;
                agent.process_key = None;
                agent.session_id = None;
                agent.starting = None;
            }
        }
        Ok(())
    })
}

/// A start found its conversation gone from its sandbox: it fails, and
/// forgets that conversation, so the owner's next start is a fresh one with
/// its brief. Only while the start's claim holds.
pub(crate) fn conversation_gone(folder: &str, id: &str, claimed: i64, detail: &str) -> Result<()> {
    update(|store| {
        if let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.folder == folder
                && agent.id == id
                && !agent.superseded
                && agent.starting == Some(claimed)
        }) {
            agent.starting = None;
            agent.conversation_key = None;
            agent.process_key = None;
            agent.session_id = None;
            agent.failed = Some(Failure::new(
                "conversation_gone",
                Some(format!("{detail}; starting it again starts a fresh one")),
            ));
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
        agent.idle_stopped = false;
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
pub(crate) fn start(folder: &str, id: &str) -> Result<DeclaredStarted> {
    refuse_inside()?;
    let folder = canonical(folder)?;
    update(|store| {
        let agent = store
            .agents
            .iter_mut()
            .find(|agent| agent.folder == folder && agent.id == id && agent.active())
            .with_context(|| format!("{folder} declares no agent {id} Vendetta has seen"))?;
        // Clearing a start in flight would lose the agent it starts.
        ensure!(agent.starting.is_none(), "{id} is starting already");
        agent.paused = false;
        agent.idle_stopped = false;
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
    Ok(DeclaredStarted {
        folder,
        id: id.to_owned(),
        started: true,
    })
}

/// The owner binds a declared agent to a conversation already running, so
/// trusting the folder, or its next pass, starts none beside it: `listed`,
/// a live agent as `list_agents` gave it, of the declared provider, with its
/// conversation named, in the folder's sandbox or, for a host folder, in the
/// folder. Allowed before trust; the file is the one the owner was shown.
pub(crate) fn adopt(
    folder: &str,
    id: &str,
    shown: &str,
    master: Option<&str>,
    listed: &Value,
) -> Result<Adopted> {
    refuse_inside()?;
    let folder = canonical(folder)?;
    let text = as_shown(&folder, shown, master)?
        .with_context(|| format!("{folder} has no vendetta.toml"))?;
    let known_as = files()
        .into_iter()
        .find(|file| file.folder == folder)
        .map(|file| file.checked_as);
    let checked = check(Path::new(&folder), &text, master, known_as.as_deref())?;
    let spec = checked
        .agents
        .iter()
        .find(|agent| agent.id == id)
        .with_context(|| format!("{folder}'s vendetta.toml declares no agent {id}"))?;
    let text_of = |field: &str| listed[field].as_str().unwrap_or_default();
    let (conversation, process, session) = (
        text_of("conversation_key"),
        text_of("process_key"),
        text_of("session_id"),
    );
    ensure!(
        text_of("provider") == spec.provider.as_str(),
        "{id} is declared as {}, and that agent runs {}",
        spec.provider,
        text_of("provider")
    );
    ensure!(
        !session.is_empty() && !conversation.is_empty() && conversation != process,
        "That agent has not named its conversation yet; try again once it has"
    );
    ensure!(
        listed.get("shared").is_none_or(Value::is_null),
        "That agent is another person's"
    );
    match crate::people::sandboxes::project_file::sandbox_of(&folder) {
        Some(link) => ensure!(
            listed["sandbox"]["name"] == link.sandbox.name.as_str(),
            "That agent does not run in {}'s sandbox",
            link.sandbox.name
        ),
        None => ensure!(
            listed["sandbox"].is_null()
                && fs::canonicalize(text_of("cwd")).is_ok_and(|cwd| cwd.starts_with(&folder)),
            "That agent does not run in {folder}"
        ),
    }
    let trusted = trust()?.trusts(&folder);
    update(|store| {
        ensure!(
            !store.agents.iter().any(|other| {
                other.active()
                    && !(other.folder == folder && other.id == id)
                    && (other.names(conversation) || other.names(process))
            }),
            "That agent is already another declared agent"
        );
        if let Some(bound) = store
            .agents
            .iter_mut()
            .find(|bound| bound.folder == folder && bound.id == id && !bound.superseded)
        {
            ensure!(bound.starting.is_none(), "{id} is starting already");
            if bound.names(conversation) {
                return Ok(());
            }
            // Its own conversation, if it had one, is left as superseded:
            // the id taking it back would resume it.
            bound.superseded = true;
        }
        store
            .agents
            .retain(|agent| !(agent.superseded && agent.key().is_none()));
        ensure!(
            store.agents.len() < MAX_DECLARED,
            "At most {MAX_DECLARED} declared agents"
        );
        store.agents.push(Declared {
            folder: folder.clone(),
            id: id.to_owned(),
            provider: spec.provider.as_str().to_owned(),
            cwd: spec.cwd.clone(),
            process_key: (!process.is_empty()).then(|| process.to_owned()),
            conversation_key: Some(conversation.to_owned()),
            session_id: Some(session.to_owned()),
            paused: false,
            idle_stopped: false,
            failed: None,
            superseded: false,
            untrusted: !trusted,
            starting: None,
            place: None,
            spec: spec.spec(&checked.project),
        });
        Ok(())
    })?;
    bump();
    Ok(Adopted {
        folder,
        id: id.to_owned(),
        conversation_key: conversation.to_owned(),
    })
}

/// Starts the owner asked for since the reconciler last looked: they reset
/// an agent's backoff.
pub(super) static RESTARTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

// ------------------------------------------------------------- the status

pub(super) use vendetta_protocol::project_file::{
    AgentStatus, FileStatus, Listing, Pending, ScheduleStatus,
};
use vendetta_protocol::rpc::agents::{Approved, DeclaredStarted, Trust as TrustAnswer};
use vendetta_protocol::rpc::control::Adopted;

/// A file schedule as the owner decides on it.
pub(super) fn schedule_status(schedule: &vendetta_scheduler::Schedule) -> Option<ScheduleStatus> {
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
pub(super) fn agent_status(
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

pub(super) fn publish(files: Vec<FileStatus>) {
    let mut status = STATUS.lock().unwrap();
    if *status != files {
        *status = files;
        bump();
    }
}

pub(super) fn files() -> Vec<FileStatus> {
    STATUS.lock().unwrap().clone()
}

/// `project_files`.
pub(crate) fn listing() -> Listing {
    Listing { files: files() }
}

/// Each project file's project and folder.
pub(crate) fn folders() -> Vec<(String, String)> {
    files()
        .into_iter()
        .map(|file| (file.project, file.folder))
        .collect()
}

/// The untrusted and invalid files, for the overview.
pub(crate) fn overview() -> Vec<vendetta_protocol::rpc::overview::FileSummary> {
    files()
        .into_iter()
        .filter(|file| file.state != "trusted" || !file.pending.is_empty())
        .map(|file| vendetta_protocol::rpc::overview::FileSummary {
            folder: file.folder,
            project: file.project,
            state: file.state.to_owned(),
            trusted: file.trusted,
            error: file.error,
            pending: file.pending,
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
                "idle_stopped": agent.idle_stopped,
                "failed": agent.failed.as_ref().map(|failed| &failed.reason)});
        }
    }
}

// -------------------------------------------------------------------- CLI

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Project files Vendetta found, and each declared agent's state. Trust a
    /// project, or start a paused or failed agent, from the chooser or the
    /// Vendetta app: only the owner may, and a shell cannot prove it is them.
    Status,
    /// Check a vendetta.toml as written, before it is committed: prints
    /// `{path, error}`, error null when it checks, and exits 1 when not.
    /// Trust is not looked at. Harness integrations run it after an agent
    /// writes one.
    Check { path: PathBuf },
    /// Bind a declared agent to one already running its work, so trusting
    /// the project starts none beside it. Only the owner, from a terminal
    /// they see. AGENT is its conversation or process key (`vendetta agent list`).
    Adopt {
        folder: String,
        id: String,
        agent: String,
    },
}

pub(crate) fn command(command: Command) -> Result<()> {
    let client = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "project")
        .context("The worker is not running")?;
    match command {
        Command::Status => {
            let value = client.call("project_files", json!({}))?;
            print!("{}", render(&value));
        }
        Command::Check { path } => {
            let path = std::path::absolute(&path)?;
            let value = client.call("check_project_file", json!({ "path": path }))?;
            println!("{value}");
            if !value["error"].is_null() {
                std::process::exit(1);
            }
        }
        Command::Adopt { folder, id, agent } => {
            let folder = canonical(&folder)?;
            // The file as the worker shows it now: adopting takes its hash.
            let files = client.call("project_files", json!({}))?;
            let hash = files["files"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|file| file["folder"] == folder.as_str())
                .and_then(|file| file["hash"].as_str())
                .with_context(|| format!("Vendetta has found no vendetta.toml in {folder}"))?
                .to_owned();
            let adopted = client.call(
                "adopt_declared",
                json!({"folder": folder, "id": id, "agent": agent, "hash": hash}),
            )?;
            println!("{}", serde_json::to_string_pretty(&adopted)?);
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
            Some("untrusted") => "waiting for trust: trust it from the chooser or the Vendetta app",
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
        if let Some(note) = file["note"].as_str() {
            out.push_str(&format!("  note: {note}\n"));
        }
        for agent in file["agents"].as_array().into_iter().flatten() {
            let state = match agent["state"].as_str().unwrap_or_default() {
                "untrusted" => "waiting for trust",
                "awaiting_approval" => "awaiting approval",
                "idle_stopped" => "stopped while idle",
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
        let waiting_workflows: Vec<&str> = file["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "workflow")
            .filter_map(|item| item["id"].as_str())
            .collect();
        for name in file["workflows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let waiting = if waiting_workflows.contains(&name) {
                ": awaiting approval"
            } else {
                ""
            };
            out.push_str(&format!("  workflow {name}{waiting}\n"));
        }
        if !pending.is_empty()
            || !waiting_workflows.is_empty()
            || file["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|a| a["state"] == "awaiting_approval")
        {
            out.push_str("  approve what it added from the chooser or the Vendetta app\n");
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
provider = "fixture"
brief = "Lead it"
[agents.backend]
provider = "fixture"
manager = "lead"
cwd = "backend"
[agents.db]
provider = "fixture"
manager = "backend"
[schedules.nightly]
cron = "0 3 * * *"
agent = "lead"
prompt = "Review"
[schedules.deps]
provider = "fixture"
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
        assert!(nightly.id.starts_with(vendetta_scheduler::SCHEDULE_PREFIX));
        assert_eq!(nightly.provider, "fixture");
        assert_eq!(nightly.tmux_session, "shop");
        assert_eq!(
            nightly.source.as_ref().unwrap().agent.as_deref(),
            Some("lead")
        );
        assert!(checked.schedules.iter().any(|s| s.reuse));
    }

    #[test]
    fn a_file_names_workflows_and_trusting_approves_them() {
        let (_temp, folder) = folder();
        let text = "project = \"shop\"\nworkflows = [\"careful-teams\", \"nobody\"]\n";
        let checked = check(&folder, text, None, None).unwrap();
        assert_eq!(checked.workflows, ["careful-teams", "nobody"]);
        assert!(
            check(&folder, "project = \"shop\"\n", None, None)
                .unwrap()
                .workflows
                .is_empty()
        );
        assert_eq!(
            items_in(text),
            ["workflow:careful-teams", "workflow:nobody"]
                .map(str::to_owned)
                .into()
        );
        // Names have no version: only agents and schedules change in place.
        assert!(versions_in(text).is_empty());
        for (bad, why) in [
            ("workflows = [\"Careful\"]", "not a workflow name"),
            ("workflows = [\"a\", \"a\"]", "named twice"),
            ("workflows = \"a\"", "invalid type"),
        ] {
            let error = check(&folder, bad, None, Some("shop"))
                .err()
                .map(|error| format!("{error:#}"))
                .unwrap_or_default();
            assert!(error.contains(why), "{bad}: {error}");
        }
        let many = (0..17)
            .map(|n| format!("\"w{n}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let error = check(
            &folder,
            &format!("workflows = [{many}]"),
            None,
            Some("shop"),
        )
        .err()
        .map(|error| format!("{error:#}"))
        .unwrap_or_default();
        assert!(error.contains("at most 16"), "{error}");
    }

    fn tables(text: &str) -> (Tables, Tables) {
        let mut table: toml::Table = toml::from_str(text).unwrap();
        let mut take = |key: &str| -> Tables {
            match table.remove(key) {
                Some(toml::Value::Table(by_id)) => by_id
                    .into_iter()
                    .map(|(id, value)| (id, value.as_table().unwrap().clone()))
                    .collect(),
                _ => Tables::new(),
            }
        };
        (take("agents"), take("schedules"))
    }

    #[test]
    fn a_workflows_agents_and_schedules_check_as_a_files_under_its_name() {
        let (_temp, folder) = folder();
        let (agents, schedules) = tables(
            r#"
[agents.general]
provider = "fixture"
manager = true
role = "lead"
[agents.helper]
provider = "fixture"
manager = "general"
cwd = "backend"
[schedules.review]
agent = "general"
prompt = "Review the pull request in the data."
"#,
        );
        check_declared(&agents, &schedules, &["lead"]).unwrap();
        let (agents_in, schedules_in) =
            check_workflow(&folder, "shop", None, "flow", &agents, &schedules).unwrap();
        let ids: Vec<_> = agents_in.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, ["flow.general", "flow.helper"]);
        assert_eq!(agents_in[0].role.as_deref(), Some("lead"));
        assert_eq!(agents_in[1].managed_by.as_deref(), Some("flow.general"));
        assert!(agents_in[1].cwd.ends_with("shop/backend"));
        let review = &schedules_in[0];
        let source = review.source.as_ref().unwrap();
        assert_eq!(source.id, "flow.review");
        assert_eq!(source.agent.as_deref(), Some("flow.general"));
        assert_eq!(
            review.id,
            vendetta_scheduler::schedule_id(folder.to_str().unwrap(), "flow.review")
        );
        // Neither cron nor at: only a trigger runs it.
        assert!(review.cron.is_none() && review.at.is_none());
        assert_eq!(review.tmux_session, "shop");
        // Its project's trust is all it needs; a file's own ids need approval.
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");
        let folder = folder.to_str().unwrap();
        let mut trust = Trust::default();
        trust.projects.insert(
            project_key(folder).unwrap(),
            Trusted {
                trusted_ms: 1,
                approved: BTreeSet::new(),
                versions: BTreeMap::new(),
            },
        );
        assert!(trust.approves(folder, "agent", "flow.general"));
        assert!(trust.approves(folder, "schedule", "flow.review"));
        assert!(!trust.approves(folder, "agent", "general"));
        assert!(!Trust::default().approves(folder, "agent", "flow.general"));
        for (text, roles, why) in [
            (
                "[agents.a]
role = \"nobody\"",
                vec![],
                "not one of the workflow's [roles]",
            ),
            (
                "[agents.a]
bogus = 1",
                vec![],
                "unknown field",
            ),
            (
                "[agents.a]
cwd = \"..\"",
                vec![],
                "leaves the project folder",
            ),
            (
                "[agents.a]
manager = \"b\"",
                vec![],
                "not another",
            ),
            (
                "[schedules.s]\nprompt = \"x\"\nagent = \"b\"",
                vec![],
                "not one of the workflow's agents",
            ),
            (
                "[schedules.s]\nprompt = \"x\"\ncron = \"nope\"",
                vec![],
                "schedules.s",
            ),
        ] {
            let (agents, schedules) = tables(text);
            let error = check_declared(&agents, &schedules, &roles)
                .err()
                .map(|error| format!("{error:#}"))
                .unwrap_or_default();
            assert!(error.contains(why), "{text}: {error}");
        }
    }

    #[test]
    fn bad_files_say_why() {
        let (_temp, folder) = folder();
        for (text, why) in [
            ("[agents.a]\nbogus = 1", "unknown field"),
            ("[agents.A]", "a-z"),
            ("[agents.a]\nprovider = \"absent\"", "cannot be declared"),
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
        assert!(error.contains("Vendetta's own project"), "{error}");
    }

    #[test]
    fn a_sandboxes_folders_are_checked_by_path_alone() {
        let clone = Path::new("/state/sandboxes/shop/shop");
        assert_eq!(
            inside_clone(clone, None, "agents.a").unwrap(),
            "/state/sandboxes/shop/shop"
        );
        assert_eq!(
            inside_clone(clone, Some("./api/src"), "agents.a").unwrap(),
            "/state/sandboxes/shop/shop/api/src"
        );
        for bad in ["..", "api/../../x", "/etc"] {
            assert!(inside_clone(clone, Some(bad), "agents.a").is_err(), "{bad}");
        }
        let folder = "/state/sandboxes/shop/shop";
        inside_by_path(folder, folder).unwrap();
        inside_by_path(folder, "/state/sandboxes/shop/shop/api").unwrap();
        assert!(inside_by_path(folder, "/state/sandboxes/shop/shop/../x").is_err());
        assert!(inside_by_path(folder, "/state/sandboxes/shop/shopping").is_err());
    }

    #[test]
    fn a_sandbox_projects_agents_run_in_its_sandbox() {
        assert_eq!(in_sandbox(None, "shop"), ("shop".into(), None));
        assert_eq!(in_sandbox(Some("shop"), "shop"), ("shop".into(), None));
        let (project, note) = in_sandbox(Some("Shop Company"), "shop");
        assert_eq!(project, "shop");
        assert!(note.unwrap().contains("\"Shop Company\" is ignored"));
    }

    #[test]
    fn a_sandbox_knows_only_what_its_host_declares() {
        assert!(!sandbox_declares(&["claude:abc"]));
        // Only inside a sandbox.
        assert!(set_sandbox_declared(vec!["claude:abc".into()]).is_err());
        *SANDBOX_DECLARED.lock().unwrap() = Some(["claude:abc".to_owned()].into());
        assert!(sandbox_declares(&["", "claude:abc"]));
        assert!(!sandbox_declares(&["claude:other", ""]));
        *SANDBOX_DECLARED.lock().unwrap() = None;
    }

    #[test]
    fn each_item_has_a_version_that_any_change_to_it_changes() {
        let text = "project = \"x\"\n[agents.a]\nbrief = \"one\"\n[agents.b]\n[schedules.s]\nprompt = \"p\"\n";
        let before = versions_in(text);
        assert_eq!(
            before.keys().collect::<Vec<_>>(),
            ["agent:a", "agent:b", "schedule:s"]
        );
        let after = versions_in(
            &text
                .replace("one", "two")
                .replace("project = \"x\"", "project = \"y\""),
        );
        assert_ne!(
            before["agent:a"], after["agent:a"],
            "a changed brief is a new version"
        );
        assert_eq!(before["agent:b"], after["agent:b"]);
        assert_eq!(before["schedule:s"], after["schedule:s"]);
        assert!(versions_in("not toml [").is_empty());
    }

    #[test]
    fn idle_stop_is_off_unless_the_agent_or_the_files_defaults_turn_it_on() {
        let (_temp, folder) = folder();
        let stops = |text: &str| -> Vec<(String, Option<u64>)> {
            check(&folder, text, None, None)
                .unwrap()
                .agents
                .into_iter()
                .map(|agent| (agent.id, agent.idle_stop))
                .collect()
        };
        let six = Some(6 * 60 * 60);
        assert_eq!(
            stops(
                "[agents.a]\n[agents.b]\nidle_stop = true\n[agents.c]\nidle_timeout = \"2h\"\n[agents.d]\nidle_timeout = \"30s\"\n"
            ),
            [
                ("a".into(), None),
                ("b".into(), six),
                ("c".into(), Some(7200)),
                ("d".into(), Some(30)),
            ]
        );
        assert_eq!(
            stops(
                "[defaults]\nidle_stop = true\n[agents.a]\n[agents.b]\nidle_stop = false\n[agents.c]\nidle_timeout = \"1d12h\"\n"
            ),
            [
                ("a".into(), six),
                ("b".into(), None),
                ("c".into(), Some(36 * 60 * 60)),
            ]
        );
        assert_eq!(
            stops("[defaults]\nidle_timeout = \"90m\"\n[agents.a]\n[agents.b]\nidle_stop = true\n"),
            [("a".into(), Some(5400)), ("b".into(), Some(5400))]
        );
        for bad in [
            "[agents.a]\nidle_stop = false\nidle_timeout = \"1h\"\n",
            "[defaults]\nidle_stop = false\nidle_timeout = \"1h\"\n",
            "[agents.a]\nidle_timeout = \"soon\"\n",
            "[agents.a]\nidle_timeout = \"0s\"\n",
            "[defaults]\nmodel = \"opus\"\n",
        ] {
            assert!(check(&folder, bad, None, None).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_idle_stop_marks_only_an_opted_in_agent_and_a_wake_claims_it_once() {
        let bound = |id: &str, idle_stop: Option<u64>| Declared {
            folder: "/p".into(),
            id: id.into(),
            provider: "claude".into(),
            cwd: "/p".into(),
            process_key: Some(format!("process-{id}")),
            conversation_key: Some(format!("conversation-{id}")),
            session_id: Some(id.into()),
            paused: false,
            idle_stopped: false,
            failed: None,
            superseded: false,
            untrusted: false,
            starting: None,
            place: None,
            spec: Spec {
                idle_stop,
                ..Spec::default()
            },
        };
        let mut store = Store {
            agents: vec![bound("always", None), bound("idle", Some(60))],
        };
        assert!(mark_idle_stopping(&mut store, &["conversation-always"]).is_empty());
        assert_eq!(
            mark_idle_stopping(&mut store, &["process-idle"]),
            [("/p".to_owned(), "idle".to_owned())]
        );
        assert!(store.agents[1].idle_stopped && !store.agents[1].paused);
        assert!(wake_in(&mut store, &["conversation-always"], 1).is_none());
        assert_eq!(
            wake_in(&mut store, &["conversation-idle"], 7),
            Some(("/p".into(), "idle".into(), 7))
        );
        assert!(!store.agents[1].idle_stopped);
        assert_eq!(store.agents[1].starting, Some(7));
        assert!(
            wake_in(&mut store, &["conversation-idle"], 8).is_none(),
            "a second sender finds it starting"
        );
        // The owner's pause wins over a wake.
        store.agents[1].starting = None;
        store.agents[1].idle_stopped = true;
        store.agents[1].paused = true;
        assert!(wake_in(&mut store, &["conversation-idle"], 9).is_none());
    }

    #[test]
    fn stores_are_private_and_trust_names_the_project_of_every_checkout() {
        let (temp, folder) = folder();
        let dir = temp.path().join("state");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args([
                    "-c",
                    "init.defaultBranch=main",
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                ])
                .args(args)
                .current_dir(&folder)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["worktree", "add", "-q", "-b", "side", "../side"]);
        let name = folder.to_str().unwrap().to_owned();
        let side = folder.parent().unwrap().join("side");
        assert_eq!(
            root_of(&side.join(".")).unwrap(),
            folder,
            "a worktree's root is its repository's"
        );
        assert!(
            root_of(temp.path()).is_none(),
            "a folder in no repository has no project file"
        );
        update_in(&dir, TRUST, TRUST_LOCK, |trust: &mut Trust| {
            trust.projects.insert(
                project_key(&name).unwrap(),
                Trusted {
                    trusted_ms: 1,
                    approved: items_in("[agents.a]\n[schedules.s]\nprompt = \"x\"\n"),
                    versions: Default::default(),
                },
            );
            Ok(())
        })
        .unwrap();
        let trust: Trust = load(&dir, TRUST).unwrap();
        assert!(trust.trusts(&name));
        assert!(
            trust.trusts(side.to_str().unwrap()),
            "every checkout of the project"
        );
        assert!(trust.approves(&name, "agent", "a") && trust.approves(&name, "schedule", "s"));
        assert!(!trust.approves(&name, "agent", "s"), "kinds stay apart");
        assert!(items_in("not toml [").is_empty());
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(TRUST)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
