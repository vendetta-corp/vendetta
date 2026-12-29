//! Parsing and validating `vendetta.toml` project files, path confinement,
//! idle-stop defaults, and agent/schedule specifications.

use super::{
    MAX_AGENTS, MAX_BRIEF, MAX_FILE, MAX_ID, MAX_NAME, MAX_PROMPT, MAX_SCHEDULES, MAX_WORKFLOWS,
};
use crate::projects::placement::Selector;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};
use vendetta_agents::agents::bindings::Spec;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Raw {
    pub(super) project: Option<String>,
    #[serde(default)]
    pub(super) defaults: RawDefaults,
    #[serde(default)]
    pub(super) team: RawTeam,
    #[serde(default)]
    pub(super) agents: BTreeMap<String, RawAgent>,
    #[serde(default)]
    pub(super) schedules: BTreeMap<String, RawSchedule>,
    /// Workflows installed in the owner's config, by name, for this project.
    #[serde(default)]
    pub(super) workflows: Vec<String>,
}

/// What agents started in a team in this project run with, unless named.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawTeam {
    pub(super) headless: Option<bool>,
}

/// What each agent takes unless it says otherwise.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawDefaults {
    pub(super) idle_stop: Option<bool>,
    pub(super) idle_timeout: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawAgent {
    pub(super) name: Option<String>,
    pub(super) provider: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) headless: Option<bool>,
    pub(super) cwd: Option<String>,
    pub(super) brief: Option<String>,
    pub(super) manager: Option<RawManager>,
    pub(super) idle_stop: Option<bool>,
    pub(super) idle_timeout: Option<String>,
    pub(super) on: Option<Selector>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum RawManager {
    Is(bool),
    Of(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSchedule {
    pub(super) cron: Option<String>,
    pub(super) at: Option<String>,
    pub(super) timezone: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) provider: Option<String>,
    pub(super) cwd: Option<String>,
    #[serde(default)]
    pub(super) new: bool,
    #[serde(default)]
    pub(super) reuse: bool,
    /// With `agent`: the turn a run starts alerts nobody unless flagged.
    #[serde(default)]
    pub(super) quiet: bool,
    pub(super) headless: Option<bool>,
    pub(super) prompt: String,
}

/// A checked file: what the reconciler applies.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::projects) struct Checked {
    pub(in crate::projects) folder: String,
    pub(in crate::projects) project: String,
    /// What the owner should know of how it reads, such as an ignored `project`.
    pub(in crate::projects) note: Option<String>,
    /// `[team] headless`: what agents started in a team in this project default to.
    pub(in crate::projects) team_headless: Option<bool>,
    /// Managers before their members.
    pub(in crate::projects) agents: Vec<Agent>,
    pub(in crate::projects) schedules: Vec<vendetta_scheduler::Schedule>,
    /// The workflows it names, in its order.
    pub(in crate::projects) workflows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::projects) struct Agent {
    pub(in crate::projects) id: String,
    pub(in crate::projects) name: Option<String>,
    pub(in crate::projects) provider: vendetta_protocol::ProviderId,
    pub(in crate::projects) model: Option<String>,
    pub(in crate::projects) effort: Option<String>,
    pub(in crate::projects) headless: Option<bool>,
    pub(in crate::projects) cwd: String,
    pub(in crate::projects) brief: Option<String>,
    pub(in crate::projects) manager: bool,
    /// The declared agent whose team it is in.
    pub(in crate::projects) managed_by: Option<String>,
    /// Seconds idle before it is stopped until something needs it; none
    /// keeps it always running.
    pub(in crate::projects) idle_stop: Option<u64>,
    /// Where it may run (`placement.rs`); none: the project's default place.
    pub(in crate::projects) on: Option<Selector>,
    /// The named role of its workflow it takes, for a workflow's agent.
    pub(in crate::projects) role: Option<String>,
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
        _ => vendetta_base::settings::auto_delete::duration_ms(text)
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
pub(super) fn idle_stop(
    what: &str,
    agent: &RawAgent,
    defaults: &RawDefaults,
) -> Result<Option<u64>> {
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
    pub(in crate::projects) fn spec(&self, project: &str) -> Spec {
        Spec {
            project: Some(project.to_owned()),
            name: self.name.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            manager: self.manager,
            managed_by: self.managed_by.clone(),
            idle_stop: self.idle_stop,
            role: self.role.clone(),
            headless: self.headless,
        }
    }
}

pub(super) fn check_id(kind: &str, id: &str) -> Result<()> {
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

pub(super) fn check_text(what: &str, text: &str, limit: usize) -> Result<()> {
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
pub(super) fn inside_clone(folder: &Path, cwd: Option<&str>, what: &str) -> Result<String> {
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
pub(in crate::projects) fn inside_by_path(folder: &str, cwd: &str) -> Result<()> {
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
pub(super) fn in_sandbox(named: Option<&str>, sandbox: &str) -> (String, Option<String>) {
    let note = named.filter(|named| *named != sandbox).map(|named| {
        format!("project = {named:?} is ignored: a sandbox project's agents run in its sandbox, {sandbox}")
    });
    (sandbox.to_owned(), note)
}

/// That `cwd` is still a folder inside `folder`, as it was checked: a link
/// made since must not move a launch out of the project.
pub(in crate::projects) fn still_inside(folder: &str, cwd: &str) -> Result<()> {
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
        None => vendetta_agents::agents::harnesses::default_provider()?,
    };
    ensure!(
        vendetta_agents::agents::harness::capabilities(&provider).transcripts,
        "{what}: {provider} cannot be declared; use one Vendetta resumes: {}",
        vendetta_base::harnesses::launchable()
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
pub(in crate::projects) fn check(
    folder: &Path,
    text: &str,
    master: Option<&str>,
    found: Option<&str>,
) -> Result<Checked> {
    let raw: Raw = toml::from_str(text).map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    check_raw(folder, raw, master, found)
}

pub(super) fn check_raw(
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
    let link = vendetta_people::people::sandboxes::project_file::sandbox_of(folder_text);
    let sandbox = link.as_ref().map(|link| link.sandbox.name.clone());
    // An agent naming no harness takes the one a launch there would: in a
    // sandbox, its image's.
    let unnamed = link.as_ref().and_then(|link| {
        let default = vendetta_agents::agents::harnesses::default_provider()
            .map(|provider| provider.to_string())
            .unwrap_or_default();
        link.sandbox_provider(&default)
    });
    let (project, note) = match &sandbox {
        Some(sandbox) => in_sandbox(raw_project.as_deref(), sandbox),
        None => {
            vendetta_base::settings::person::refuse_host("a project file's team")?;
            vendetta_base::settings::sandboxes::refuse_clone(folder_text)?;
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
        let choice = vendetta_agents::agents::harnesses::Choice {
            model: agent.model.clone(),
            effort: agent.effort.clone(),
        };
        vendetta_agents::agents::harnesses::arguments(&provider, &choice)
            .with_context(|| what.clone())?;
        if agent.headless == Some(true) {
            ensure!(
                vendetta_agents::agents::harness::capabilities(&provider).headless,
                "{what}.headless: {provider} agents can't run without a terminal"
            );
        }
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
            headless: agent.headless,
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
        ensure!(
            !(agent.headless == Some(true) && agent.manager),
            "agents.{}.headless: a manager can't run without a terminal yet",
            agent.id
        );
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
            vendetta_base::settings::workflows::valid_name(name),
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
                        && !schedule.reuse
                        && schedule.headless.is_none(),
                    "{what}: a schedule for a declared agent takes its provider and folder; leave out provider, cwd, new, reuse, and headless"
                );
                (agent.provider.clone(), agent.cwd.clone(), false)
            }
            None => {
                ensure!(
                    !(schedule.new && schedule.reuse),
                    "{what}: choose new or reuse, not both"
                );
                let provider = match schedule.provider.as_deref() {
                    Some(name) => vendetta_base::harnesses::get(name)
                        .filter(|harness| harness.capabilities.launchable)
                        .map(|harness| harness.id().clone())
                        .with_context(|| format!("{what}: unsupported provider {name:?}"))?,
                    None => vendetta_agents::agents::harnesses::default_provider()?,
                };
                if schedule.headless == Some(true) {
                    ensure!(
                        vendetta_agents::agents::harness::capabilities(&provider).headless,
                        "{what}.headless: {provider} agents can't run without a terminal"
                    );
                }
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
            headless: schedule.headless,
            placement: None,
        };
        vendetta_scheduler::validate(&record).with_context(|| what.clone())?;
        schedules.push(record);
    }
    Ok(Checked {
        folder: folder_text.to_owned(),
        project,
        note,
        team_headless: raw.team.headless,
        agents,
        schedules,
        workflows,
    })
}

/// Checks a `vendetta.toml` as an agent just wrote it, in its working copy,
/// as the worker checks one it reads from the default branch: why not, when
/// it does not check. Trust, which only the owner gives, is not looked at.
pub fn check_written(path: &Path, master: Option<&str>) -> Result<Option<String>> {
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
