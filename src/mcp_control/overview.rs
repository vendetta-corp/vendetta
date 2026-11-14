//! The owner's dashboard and the projects' colours.

use super::*;
use muxscope_protocol::rpc::overview::CanvasColor;

pub(super) const METHODS: &[Method] = &[
    ("overview", overview),
    ("project_colors", project_colors),
    ("canvas_color", canvas_color),
];

/// The owner's dashboard: agents by what they need, recent ends,
/// the next scheduled runs, and today's personal tasks.
fn overview(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    empty(&arguments)?;
    let (agents, history) = control.one_scan(OVERVIEW_SCAN, |this| {
        anyhow::Ok((
            this.call("list_agents", json!({}))?,
            this.call("list_history", json!({}))?,
        ))
    })?;
    let schedules = crate::scheduling::snapshot().ok();
    let now = chrono::Utc::now();
    let master = crate::config::load_current()
        .map(|config| config.master.project)
        .unwrap_or_default();
    // The tasks plugin's tasks, when one serves them.
    let tasks = match crate::services::call_as_worker(
        muxscope_protocol::tasks::SERVICE,
        muxscope_protocol::tasks::PROJECTION,
        json!({}),
        None,
        Some(OVERVIEW_TASKS),
        &std::sync::atomic::AtomicBool::new(false),
    ) {
        Err(error) if error.to_string().starts_with("service_unknown") => {
            crate::overview::no_tasks(None)
        }
        result => result
            .map_err(|error| error.to_string())
            .and_then(|snapshot| muxscope_ui_common::tasks::TaskList::parse(&snapshot))
            .map_or_else(
                |error| crate::overview::no_tasks(Some(error)),
                |list| list.today(now),
            ),
    };
    let mut overview =
        crate::overview::build(&agents, &history, &master, schedules.as_ref(), tasks, now);
    let lists = overview
        .as_object_mut()
        .into_iter()
        .flat_map(|fields| fields.iter_mut())
        .filter(|(key, _)| matches!(key.as_str(), "attention" | "running" | "ready"))
        .map(|(_, list)| list);
    control.peek(lists);
    scheduled_by(&mut overview, &agents);
    overview["colors"] = json!(
        crate::project_colors::colors(&live_projects(&overview, &master), now.timestamp_millis())
            .unwrap_or_default()
    );
    overview["project_files"] = json!(crate::project_file::overview());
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
            let Some((_, _, pid, start)) = muxscope_protocol::process_identity(process_key) else {
                continue;
            };
            let server = servers.get(process_key).copied().unwrap_or_default();
            if let Some(schedule) = crate::launch::origin(server, pid, start).schedule {
                agent["schedule"] = json!(schedule);
            }
        }
    }
}

/// Each live project, the Master's first, which take their colours in this
/// order.
fn live_projects(overview: &Value, master: &str) -> Vec<String> {
    let mut projects: Vec<String> = Vec::new();
    if !master.is_empty() {
        projects.push(master.to_owned());
    }
    for project in overview["projects"].as_array().into_iter().flatten() {
        let Some(name) = project["name"].as_str() else {
            continue;
        };
        // A person's shared project has a colour of its own.
        let name = match project["person"].as_str() {
            Some(person) => crate::project_colors::shared_project(person, name),
            None => name.to_owned(),
        };
        if !projects.contains(&name) {
            projects.push(name);
        }
    }
    projects
}

/// Every kept project colour, as `overview` has them, without its scans:
/// what a client draws its own lists in.
fn project_colors(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    empty(&arguments)?;
    Ok(json!({
        "colors": crate::project_colors::colors(&[], chrono::Utc::now().timestamp_millis())?
    }))
}

fn canvas_color(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: CanvasColor = serde_json::from_value(arguments)?;
    let project = match &args.person {
        Some(person) => {
            ensure!(
                muxscope_protocol::valid_person_name(person),
                "Invalid person name"
            );
            crate::project_colors::shared_project(person, &args.project)
        }
        None => args.project.clone(),
    };
    crate::project_colors::recolor(&project, args.color, chrono::Utc::now().timestamp_millis())?;
    Ok(json!({}))
}

/// How long the overview waits for the tasks plugin.
const OVERVIEW_TASKS: std::time::Duration = std::time::Duration::from_secs(20);
