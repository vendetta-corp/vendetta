//! The owner's dashboard and the projects' colours.

use super::*;
use vendetta_protocol::rpc::overview::CanvasColor;

pub(super) const METHODS: &[Method] = &[
    ("overview", overview),
    ("project_colors", project_colors),
    ("canvas_color", canvas_color),
];

/// The owner's dashboard: agents by what they need, recent ends,
/// the next scheduled runs, and today's personal tasks.
fn overview(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    empty(&arguments)?;
    // The owner's apps, chats, and each linked person ask after the same
    // events: until another event, or a while, they share one overview.
    static LAST: std::sync::Mutex<Option<(u64, std::time::Instant, Value)>> =
        std::sync::Mutex::new(None);
    let published = crate::control::server::published();
    if let Some((at, when, overview)) = LAST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        && *at == published
        && when.elapsed() < OVERVIEW_REUSE
    {
        return Ok(overview.clone());
    }
    let overview = build_overview(control)?;
    *LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((published, std::time::Instant::now(), overview.clone()));
    Ok(overview)
}

/// The tasks plugin's projection, asked again only after it announced a
/// change, or after [`TASKS_REUSE`] for a plugin that restarted silently.
fn tasks_projection() -> Result<Value> {
    static LAST: std::sync::Mutex<Option<(u64, std::time::Instant, Value)>> =
        std::sync::Mutex::new(None);
    let published = crate::control::server::tasks_published();
    if let Some((at, when, projection)) = LAST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        && *at == published
        && when.elapsed() < TASKS_REUSE
    {
        return Ok(projection.clone());
    }
    let projection = vendetta_plugins::services::call_as_worker(
        vendetta_protocol::tasks::SERVICE,
        vendetta_protocol::tasks::PROJECTION,
        json!({}),
        None,
        Some(OVERVIEW_TASKS),
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    *LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((published, std::time::Instant::now(), projection.clone()));
    Ok(projection)
}

const TASKS_REUSE: std::time::Duration = std::time::Duration::from_secs(60);

/// The longest one overview answers callers while no event comes: what no
/// event announces, such as a schedule's next run, waits this long at most.
const OVERVIEW_REUSE: std::time::Duration = std::time::Duration::from_secs(2);

fn build_overview(control: &mut Control) -> Result<Value> {
    let (agents, history) = control.one_scan(OVERVIEW_SCAN, |this| {
        anyhow::Ok((
            this.call("list_agents", json!({}))?,
            this.call("list_history", json!({}))?,
        ))
    })?;
    let schedules = vendetta_scheduler::snapshot().ok();
    let now = chrono::Utc::now();
    let master = crate::config::load_current()
        .map(|config| config.master.project)
        .unwrap_or_default();
    // The tasks plugin's tasks, when one serves them.
    let tasks = match tasks_projection() {
        Err(error) if error.to_string().starts_with("service_unknown") => {
            crate::agents::overview::no_tasks(None)
        }
        result => result
            .map_err(|error| error.to_string())
            .and_then(|snapshot| vendetta_ui_common::tasks::TaskList::parse(&snapshot))
            .map_or_else(
                |error| crate::agents::overview::no_tasks(Some(error)),
                |list| list.today(now),
            ),
    };
    let mut overview =
        crate::agents::overview::build(&agents, &history, &master, schedules.as_ref(), tasks, now);
    let lists = overview
        .as_object_mut()
        .into_iter()
        .flat_map(|fields| fields.iter_mut())
        .filter(|(key, _)| matches!(key.as_str(), "attention" | "running" | "ready"))
        .map(|(_, list)| list);
    control.peek(lists);
    scheduled_by(&mut overview, &agents);
    overview["project_files"] = json!(crate::projects::file::overview());
    Ok(overview)
}

/// Marks each live agent a schedule started with that schedule's id.
fn scheduled_by(overview: &mut Value, agents: &Value) {
    let servers: std::collections::HashMap<&str, &str> = agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry["process_key"].as_str()?,
                entry["server_key"].as_str().unwrap_or_default(),
            ))
        })
        .collect();
    for key in ["attention", "running", "ready"] {
        for agent in overview[key].as_array_mut().into_iter().flatten() {
            let process_key = agent["process_key"].as_str().unwrap_or_default();
            let Some((_, _, pid, start)) = vendetta_protocol::process_identity(process_key) else {
                continue;
            };
            let server = servers.get(process_key).copied().unwrap_or_default();
            if let Some(schedule) = crate::agents::launch::origin(server, pid, start).schedule {
                agent["schedule"] = json!(schedule);
            }
        }
    }
}

/// Every kept project colour, what a client draws its lists in. A live
/// project without one takes one first, the Master's before the rest.
fn project_colors(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    empty(&arguments)?;
    let agents = control.one_scan(OVERVIEW_SCAN, |this| this.call("list_agents", json!({})))?;
    let master = crate::config::load_current()
        .map(|config| config.master.project)
        .unwrap_or_default();
    let mut live: Vec<String> = Vec::new();
    for project in std::iter::once(master).chain(crate::agents::overview::live_projects(&agents)) {
        if !project.is_empty() && !live.contains(&project) {
            live.push(project);
        }
    }
    Ok(json!({
        "colors": crate::projects::colors::colors(&live, chrono::Utc::now().timestamp_millis())?
    }))
}

fn canvas_color(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let args: CanvasColor = serde_json::from_value(arguments)?;
    let project = match &args.person {
        Some(person) => {
            ensure!(
                vendetta_protocol::valid_person_name(person),
                "Invalid person name"
            );
            crate::projects::colors::shared_project(person, &args.project)
        }
        None => args.project.clone(),
    };
    crate::projects::colors::recolor(&project, args.color, chrono::Utc::now().timestamp_millis())?;
    Ok(json!({}))
}

/// How long the overview waits for the tasks plugin.
const OVERVIEW_TASKS: std::time::Duration = std::time::Duration::from_secs(20);
