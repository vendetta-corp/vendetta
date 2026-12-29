//! Workflow agent and schedule declarations in `vendetta.toml` and resolving
//! `workflow:` schedule triggers.

use super::check::{
    Agent, Raw, RawManager, check_id, check_raw, check_text, idle_stop, inside_clone,
};
use super::trust::trust;
use super::{MAX_AGENTS, MAX_BRIEF, MAX_NAME, MAX_PROMPT, MAX_SCHEDULES, project_key};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, path::Path};

/// A workflow's `[agents]` or `[schedules]`, by id, as its manifest has them.
pub type Tables = BTreeMap<String, toml::Table>;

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
    let managers: std::collections::BTreeSet<&str> = raw
        .agents
        .values()
        .filter_map(|agent| match &agent.manager {
            Some(RawManager::Of(of)) => Some(of.as_str()),
            _ => None,
        })
        .collect();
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
        let is_manager =
            matches!(agent.manager, Some(RawManager::Is(true))) || managers.contains(id.as_str());
        ensure!(
            !(agent.headless == Some(true) && is_manager),
            "{what}.headless: a manager can't run without a terminal yet"
        );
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
            ensure!(
                schedule.headless.is_none(),
                "{what}: a schedule for a declared agent takes its provider and folder; leave out headless"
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
pub(in crate::projects) fn check_workflow(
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
pub(in crate::projects) fn from_workflow(id: &str) -> bool {
    id.contains('.')
}

/// The schedules a trigger's `workflow:NAME/ID` names: that workflow's
/// schedule in each trusted project it applies in, or with `@PROJECT`, in
/// that one. None: `target` is a schedule's own id.
pub fn workflow_schedules(target: &str) -> Result<Option<Vec<String>>> {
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
