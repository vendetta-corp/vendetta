//! The owner's dashboard and the canvas.

use super::*;

pub(super) const METHODS: &[Method] = &[
    ("overview", overview),
    ("canvas", canvas),
    ("canvas_move", canvas_move),
    ("canvas_tidy", canvas_tidy),
    ("canvas_color", canvas_color),
];

/// The owner's dashboard: agents by what they need, recent ends,
/// the next scheduled runs, and today's personal tasks.
fn overview(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    empty(&arguments)?;
    let (agents, history) = control.one_scan(BOARD_SCAN, |this| {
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
    // The Personal Hub plugin's tasks, when it serves them.
    let tasks = match crate::services::call_as_worker(
        muxscope_protocol::services::PERSONAL_HUB,
        "projection",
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
            .and_then(|snapshot| crate::tasks_ui::TaskList::parse(&snapshot))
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
    overview["project_files"] = json!(crate::project_file::overview());
    Ok(overview)
}

/// The board the desktop clients draw: every live agent as a
/// window in its project's frame, where the owner left it.
fn canvas(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: CanvasArgs = serde_json::from_value(arguments)?;
    let heights = crate::canvas::heights(&args.sizes)?;
    let mut parts = control.canvas_windows(args.exited)?;
    control.peek([&mut parts.windows]);
    let Value::Array(windows) = parts.windows else {
        unreachable!("canvas windows are a list");
    };
    crate::canvas::build(
        windows,
        parts.notes,
        &parts.members,
        &parts.master,
        &heights,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn canvas_move(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: CanvasMoves = serde_json::from_value(arguments)?;
    let heights = crate::canvas::heights(&args.sizes)?;
    let parts = control.canvas_windows(args.exited)?;
    crate::canvas::r#move(
        &args.moves,
        &parts.members,
        &parts.master,
        &heights,
        chrono::Utc::now().timestamp_millis(),
    )?;
    Ok(json!({}))
}

fn canvas_tidy(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: CanvasTidy = serde_json::from_value(arguments)?;
    let parts = control.canvas_windows(args.exited)?;
    crate::canvas::tidy(&parts.members, chrono::Utc::now().timestamp_millis())?;
    Ok(json!({}))
}

fn canvas_color(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: CanvasColor = serde_json::from_value(arguments)?;
    let parts = control.canvas_windows(false)?;
    let project = match &args.person {
        Some(person) => {
            ensure!(
                muxscope_protocol::valid_person_name(person),
                "Invalid person name"
            );
            crate::canvas::shared_project(person, &args.project)
        }
        None => args.project.clone(),
    };
    crate::canvas::recolor(
        &project,
        args.color,
        &parts.members,
        chrono::Utc::now().timestamp_millis(),
    )?;
    Ok(json!({}))
}

/// How long the overview waits for the Personal Hub's tasks.
const OVERVIEW_TASKS: std::time::Duration = std::time::Duration::from_secs(20);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasMoves {
    moves: Vec<crate::canvas::Move>,
    #[serde(default)]
    sizes: Vec<crate::canvas::Size>,
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasArgs {
    #[serde(default)]
    sizes: Vec<crate::canvas::Size>,
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasTidy {
    #[serde(default)]
    exited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasColor {
    project: String,
    color: u32,
    /// Whose shared project, for a frame another person's project draws.
    #[serde(default)]
    person: Option<String>,
}
