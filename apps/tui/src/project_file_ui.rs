//! The chooser's view of project files: the worker's `project_files`, read
//! back strictly into the core's own types, the declared agents not running
//! yet, and the owner's decisions (trust, approve, stop trusting, start),
//! each confirmed with what the listing says it runs and sent with the hash
//! the listing named.
use crate::ui::Badge as _;
use ratatui::prelude::*;
use serde_json::{Value, json};
use vendetta_protocol::project_file::{AgentStatus, FileStatus, Pending, ScheduleStatus};
use vendetta_ui_common::icons::{Icon, IconSet};

use crate::dialog::{FG, MUTED};
const RED: Color = crate::dialog::RED;

/// A project's `vendetta.toml`, as `project_files` lists it.
pub(crate) type File = FileStatus;
/// One agent it declares.
pub(crate) type Agent = AgentStatus;

/// A listed agent's or conversation's `declared`: its file, id, and state
/// (`running`, `paused`, `idle_stopped`, or `failed`) with the failure's reason.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Mark {
    pub folder: String,
    /// The worker that runs the file.
    pub worker: Option<String>,
    pub id: String,
    pub state: String,
    pub reason: Option<String>,
}

/// A `list_agents` or `list_history` entry's `declared`.
pub(crate) fn mark(value: &Value) -> Option<Mark> {
    let declared = value
        .get("declared")
        .filter(|declared| declared.is_object())?;
    let failed = declared["failed"].as_str().map(str::to_owned);
    Some(Mark {
        folder: declared["folder"].as_str()?.to_owned(),
        worker: declared["worker"].as_str().map(str::to_owned),
        id: declared["id"].as_str()?.to_owned(),
        state: if failed.is_some() {
            "failed"
        } else if declared["paused"] == true {
            "paused"
        } else if declared["idle_stopped"] == true {
            "idle_stopped"
        } else {
            "running"
        }
        .into(),
        reason: failed,
    })
}

/// What tells a project file from every other: its folder on its worker, as
/// two workers may each run one in the same folder.
pub(crate) fn place(folder: &str, worker: Option<&str>) -> String {
    match worker {
        Some(worker) => format!("{worker}:{folder}"),
        None => folder.to_owned(),
    }
}

/// The tree row key of a declared agent not running yet, in the file at `place`.
pub(crate) fn row_key(place: &str, id: &str) -> String {
    format!("{ROW_PREFIX}{place}\x1f{id}")
}

pub(crate) const ROW_PREFIX: &str = "declared:";

/// The key of a project's file row, by the file's place.
pub(crate) fn file_row_key(place: &str) -> String {
    format!("{FILE_ROW_PREFIX}{place}")
}

pub(crate) const FILE_ROW_PREFIX: &str = "toml:";

/// How the chooser shows a project file.
pub(crate) trait FileShown {
    /// Its [`place`].
    fn place(&self) -> String;
    /// ` on WORKER`, whose folder it names; nothing where no coordinator is.
    fn on(&self) -> String;
    fn icon(&self) -> Option<Icon>;
    fn summary(&self) -> String;
    fn opens_by_default(&self) -> bool;
}

impl FileShown for FileStatus {
    fn place(&self) -> String {
        place(&self.folder, self.worker.as_deref())
    }

    fn on(&self) -> String {
        on(self.worker.as_deref())
    }

    /// The file's mark beside its project, when it needs the owner.
    fn icon(&self) -> Option<Icon> {
        match self.state {
            // One that does not check needs fixing before it can be trusted.
            _ if self.error.is_some() => Some(Icon::Invalid),
            "untrusted" => Some(Icon::Untrusted),
            "invalid" => Some(Icon::Invalid),
            "missing" => Some(Icon::Missing),
            _ if !self.pending.is_empty() => Some(Icon::Awaiting),
            _ => None,
        }
    }

    /// The file's state in a few words, as its folded row says it.
    fn summary(&self) -> String {
        let state = match self.state {
            _ if self.error.is_some() => "Invalid",
            "untrusted" => "Waiting for trust",
            "missing" => "Missing",
            _ => "Trusted",
        };
        match self.pending.len() {
            0 => state.into(),
            waiting => format!("{state} · {waiting} awaiting approval"),
        }
    }

    /// Whether its row is open unless the owner folded or opened it: while
    /// the file, or a declared agent that failed, needs the owner.
    fn opens_by_default(&self) -> bool {
        self.icon().is_some() || self.agents.iter().any(|agent| agent.state == "failed")
    }
}

/// When a schedule runs, in words, with its timing as the file gives it.
pub(crate) fn in_words(schedule: &ScheduleStatus) -> String {
    match (&schedule.cron, &schedule.at) {
        (Some(cron), _) => {
            let words = crate::scheduling_ui::cron_words(cron);
            match &schedule.timezone {
                Some(zone) => format!("{words}, {zone} ({cron})"),
                None => format!("{words}, UTC: the file names no timezone ({cron})"),
            }
        }
        (None, Some(at)) => format!("Once, at {at}"),
        (None, None) => "Only when run now".into(),
    }
}

/// The mark of a declared agent's state; none while it runs.
pub(crate) fn agent_icon(state: &str, reason: Option<&str>) -> Option<Icon> {
    Some(match state {
        "paused" => Icon::Paused,
        "idle_stopped" => Icon::IdleStopped,
        "failed" if reason.is_some_and(|reason| reason.starts_with("start_uncertain")) => {
            Icon::Uncertain
        }
        "failed" => Icon::Failed,
        "superseded" => Icon::Superseded,
        "awaiting_approval" => Icon::Awaiting,
        "untrusted" => Icon::Untrusted,
        "waiting" | "starting" => Icon::Clock,
        _ => return None,
    })
}

/// Whether the owner's start applies: a paused, idle-stopped, or failed
/// declared agent.
pub(crate) fn startable(state: &str) -> bool {
    matches!(state, "paused" | "idle_stopped" | "failed")
}

/// A `project_files` reply, read back into the core's types: anything they
/// do not name is an error, never guessed at.
pub(crate) fn parse(listing: Value) -> Result<Vec<File>, String> {
    serde_json::from_value::<vendetta_protocol::project_file::Listing>(listing)
        .map(|listing| listing.files)
        .map_err(|error| format!("The worker's project_files did not read back: {error}"))
}

/// When a schedule runs.
fn timing(schedule: &ScheduleStatus) -> String {
    match (&schedule.cron, &schedule.at) {
        (Some(cron), _) => format!(
            "cron {cron} {}",
            schedule.timezone.as_deref().unwrap_or("UTC")
        ),
        (None, Some(at)) => format!("once at {at}"),
        (None, None) => "run now only".into(),
    }
}

/// What a schedule prompts or starts.
fn target(file: &File, schedule: &ScheduleStatus) -> String {
    match &schedule.agent {
        Some(agent) => format!("prompts {}", file.name_of(agent)),
        None => {
            let provider = crate::harnesses::name(&schedule.provider);
            let which = if schedule.reuse { "the same" } else { "a new" };
            match &schedule.cwd {
                Some(cwd) => format!("{which} {provider} agent in {cwd}"),
                None => format!("{which} {provider} agent"),
            }
        }
    }
}

/// What a decision lists of an agent: provider, model, effort, and team.
fn agent_row(file: &File, agent: &AgentStatus, icons: &IconSet) -> Line<'static> {
    let muted = Style::default().fg(MUTED);
    let (glyph, color) = icons.badge(&agent.provider);
    let mut about = vec![crate::harnesses::name(&agent.provider)];
    about.extend(agent.model.clone());
    about.extend(agent.effort.clone());
    if agent.manages {
        about.push(format!("{} manages a team", icons.get(Icon::Manager)));
    }
    if let Some(manager) = &agent.manager {
        about.push(format!("in {}'s team, muted", file.name_of(manager)));
    }
    Line::from(vec![
        Span::styled(format!("  {glyph} "), Style::default().fg(color)),
        Span::styled(
            agent.shown_name().to_owned(),
            Style::default().fg(FG).bold(),
        ),
        Span::styled(format!(" ({})", agent.id), muted),
        Span::styled(format!(" · {}", about.join(" · ")), muted),
    ])
}

fn schedule_row(file: &File, schedule: &ScheduleStatus) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {} ", schedule.id),
            Style::default().fg(FG).bold(),
        ),
        Span::styled(
            format!("· {} · {}", timing(schedule), target(file, schedule)),
            Style::default().fg(MUTED),
        ),
    ])
}

/// What the owner decides about a file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Decision {
    Trust,
    Untrust,
    /// Approve these `(kind, id)` items it added.
    Approve(Vec<(String, String)>),
}

/// A decision waiting for the owner's confirmation, with what it lists.
#[derive(Clone, Debug)]
pub(crate) struct Confirm {
    pub folder: String,
    /// The worker that runs the file.
    pub worker: Option<String>,
    pub hash: String,
    pub decision: Decision,
    pub title: String,
    pub lines: Vec<Line<'static>>,
    pub note: String,
}

impl Confirm {
    /// What the footer says while the worker is asked.
    pub(crate) fn progress(&self) -> &'static str {
        match self.decision {
            Decision::Trust => "Trusting…",
            Decision::Untrust => "Untrusting…",
            Decision::Approve(_) => "Approving…",
        }
    }
}

/// The decision the trust key makes on `file`: trusting it, approving what
/// it added (or only the item `only` names), or stopping trusting it, listing
/// what the listing says the file as hashed runs.
pub(crate) fn decide(
    file: &File,
    only: Option<(&str, &str)>,
    icons: &IconSet,
) -> Result<Confirm, String> {
    let file_name = format!("{}/vendetta.toml", file.folder.trim_end_matches('/'));
    let muted = Style::default().fg(MUTED);
    let pending: Vec<&Pending> = file
        .pending
        .iter()
        .filter(|item| only.is_none_or(|(kind, id)| item.kind == kind && item.id == id))
        .collect();
    // An invalid file is never trusted or approved; its folder, when
    // trusted, can still be untrusted.
    if file.error.is_some() && (!file.trusted || only.is_some()) {
        return Err(format!(
            "{file_name} does not check, so nothing in it can be trusted or approved: {}",
            file.error.as_deref().unwrap_or("fix it first")
        ));
    }
    if only.is_some() && pending.is_empty() {
        return Err("That item no longer waits for approval.".into());
    }
    let mut lines = vec![Line::styled(format!("{file_name}{}", file.on()), muted)];
    let mut workflows: Vec<&str> = Vec::new();
    let (decision, agents, schedules): (Decision, Vec<&AgentStatus>, Vec<&ScheduleStatus>) =
        match file.state {
            "untrusted" => {
                workflows = file.workflows.iter().map(String::as_str).collect();
                (
                    Decision::Trust,
                    // Old bindings the file dropped are not what it starts.
                    file.agents
                        .iter()
                        .filter(|agent| agent.state != "superseded")
                        .collect(),
                    file.schedules.iter().collect(),
                )
            }
            "trusted" if !pending.is_empty() => {
                let mut agents = Vec::new();
                let mut schedules = Vec::new();
                for item in &pending {
                    match (item.kind, &item.agent, &item.schedule) {
                        ("agent", Some(agent), None) => agents.push(agent),
                        ("schedule", None, Some(schedule)) => schedules.push(schedule),
                        ("workflow", None, None) => workflows.push(item.id.as_str()),
                        _ => {
                            return Err(format!(
                                "The worker listed {} {} without what it starts; try again in a moment.",
                                item.kind, item.id
                            ));
                        }
                    }
                }
                (
                    Decision::Approve(
                        pending
                            .iter()
                            .map(|item| (item.kind.to_owned(), item.id.clone()))
                            .collect(),
                    ),
                    agents,
                    schedules,
                )
            }
            _ => {
                return Ok(Confirm {
                    folder: file.folder.clone(),
                    worker: file.worker.clone(),
                    hash: file.hash.clone(),
                    decision: Decision::Untrust,
                    title: format!("Stop trusting {}'s vendetta.toml?", file.project),
                    lines,
                    note: "Its agents keep running as ordinary agents, and its schedules are removed. Trusting it again picks up the same conversations.".into(),
                });
            }
        };
    if agents.is_empty() && schedules.is_empty() && workflows.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled("It declares nothing yet.", muted));
    }
    if !agents.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Starts and keeps running:",
            Style::default().fg(FG),
        ));
        lines.extend(agents.iter().map(|agent| agent_row(file, agent, icons)));
    }
    if !schedules.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled("Schedules:", Style::default().fg(FG)));
        lines.extend(
            schedules
                .iter()
                .map(|schedule| schedule_row(file, schedule)),
        );
    }
    if !workflows.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Applies your installed workflows to its agents:",
            Style::default().fg(FG),
        ));
        lines.extend(
            workflows
                .iter()
                .map(|name| Line::styled(format!("  {name}"), Style::default().fg(FG))),
        );
    }
    let (title, note) = match &decision {
        Decision::Trust => (
            format!("Trust {}'s vendetta.toml?", file.project),
            "Later edits to these apply without asking; anything the file adds later waits for your approval.",
        ),
        _ => (
            format!("Approve what {}'s vendetta.toml added?", file.project),
            "Started or scheduled on the worker's next pass; later edits to them apply without asking.",
        ),
    };
    Ok(Confirm {
        folder: file.folder.clone(),
        worker: file.worker.clone(),
        hash: file.hash.clone(),
        decision,
        title,
        lines,
        note: note.into(),
    })
}

/// Sends a confirmed decision, one call per item; an unknown outcome is never
/// retried. The notice for the footer, or why it was refused.
pub(crate) fn send(server: &crate::server::Server, confirm: &Confirm) -> Result<String, String> {
    let refused = |error: anyhow::Error| format!("{error:#}");
    match &confirm.decision {
        Decision::Trust | Decision::Untrust => {
            let trusted = confirm.decision == Decision::Trust;
            let mut params = json!({"folder": confirm.folder, "trusted": trusted});
            named(&mut params, confirm.worker.as_deref());
            if trusted {
                params["hash"] = json!(confirm.hash);
            }
            server.call("trust_project", params).map_err(refused)?;
            Ok(if trusted {
                "Trusted; its agents start a few at a time.".into()
            } else {
                "No longer trusted; its agents run on unmanaged.".into()
            })
        }
        Decision::Approve(items) => {
            for (done, (kind, id)) in items.iter().enumerate() {
                let mut params = json!({"folder": confirm.folder, "kind": kind, "id": id,
                    "hash": confirm.hash});
                named(&mut params, confirm.worker.as_deref());
                server
                    .call("approve_project_item", params)
                    .map_err(|error| {
                        format!("{} approved; {kind} {id} was not: {error:#}", done)
                    })?;
            }
            Ok(format!(
                "Approved {} item{}.",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            ))
        }
    }
}

/// Starts a paused or failed declared agent again.
pub(crate) fn start(
    server: &crate::server::Server,
    folder: &str,
    worker: Option<&str>,
    id: &str,
) -> Result<String, String> {
    let mut params = json!({"folder": folder, "id": id});
    named(&mut params, worker);
    server
        .call("start_declared", params)
        .map(|_| "Starting it on the worker's next pass.".into())
        .map_err(|error| format!("{error:#}"))
}

/// What the file's state means and what the trust key does about it.
fn state_note(file: &File, icons: &IconSet, trust_key: &str) -> String {
    match file.state {
        "untrusted" if file.error.is_some() => format!(
            "{} Waiting for your trust, but it does not check: {}. Fix it to trust it.",
            icons.get(Icon::Untrusted),
            file.error.as_deref().unwrap_or_default()
        ),
        "untrusted" => format!(
            "{} Waiting for your trust: nothing in it runs. {trust_key} lists what it starts and trusts it.",
            icons.get(Icon::Untrusted)
        ),
        "invalid" => format!(
            "{} Invalid: {}. Nothing changes until it checks; below is what runs now.{}",
            icons.get(Icon::Invalid),
            file.error.as_deref().unwrap_or("it does not check"),
            if file.trusted {
                format!(" {trust_key} stops trusting it.")
            } else {
                String::new()
            }
        ),
        "missing" => format!(
            "{} Gone or empty: what it declared runs on. {trust_key} stops trusting it.",
            icons.get(Icon::Missing)
        ),
        _ if !file.pending.is_empty() => format!(
            "{} {} item{} added since you trusted it wait{} for approval; {trust_key} lists and approves them.",
            icons.get(Icon::Awaiting),
            file.pending.len(),
            if file.pending.len() == 1 { "" } else { "s" },
            if file.pending.len() == 1 { "s" } else { "" },
        ),
        _ => format!("Trusted. {trust_key} stops trusting it."),
    }
}

/// Names the worker that runs the file in a call about it.
fn named(params: &mut serde_json::Value, worker: Option<&str>) {
    if let Some(worker) = worker {
        params["at"] = json!(worker);
    }
}

pub(crate) fn on(worker: Option<&str>) -> String {
    worker
        .map(|worker| format!(" on {worker}"))
        .unwrap_or_default()
}

/// What the preview shows of a file: where it is, its state and why, and
/// what it declares.
pub(crate) fn detail(file: &File, icons: &IconSet, trust_key: &str) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let mut lines = vec![Line::styled(
        format!(
            "{} {}/vendetta.toml{}",
            icons.get(Icon::Declared),
            file.folder.trim_end_matches('/'),
            file.on()
        ),
        Style::default().fg(FG).bold(),
    )];
    lines.push(Line::raw(state_note(file, icons, trust_key)));
    if !file.agents.is_empty() {
        lines.push(Line::raw(""));
        for agent in &file.agents {
            lines.push(agent_line(agent, icons));
        }
    }
    if !file.schedules.is_empty() {
        lines.push(Line::raw(""));
        for schedule in &file.schedules {
            let waiting = if file
                .pending
                .iter()
                .any(|item| item.kind == "schedule" && item.id == schedule.id)
            {
                format!(" {}", icons.get(Icon::Awaiting))
            } else {
                String::new()
            };
            lines.push(Line::styled(
                format!("{} · {}{waiting}", schedule.id, timing(schedule)),
                muted,
            ));
        }
    }
    lines
}

/// A declared agent's state for people.
fn agent_state(state: &str) -> &'static str {
    match state {
        "running" => "running",
        "starting" => "starting",
        "waiting" => "waiting to start",
        "paused" => "paused",
        "idle_stopped" => "stopped while idle; a prompt, schedule, or team update starts it",
        "failed" => "failed",
        "superseded" => "no longer in the file; runs on as an ordinary agent",
        "awaiting_approval" => "waiting for your approval",
        "untrusted" => "waiting for the file's trust",
        _ => "unknown",
    }
}

/// Everything the chooser knows of a file, for its info dialog: where it is,
/// its state and what that means, its agents, schedules, and what waits for
/// approval, then `actions`, what the trust key does here. Prompts and briefs
/// never reach the chooser.
pub(crate) fn info(
    file: &File,
    icons: &IconSet,
    trust_key: &str,
    actions: Option<&str>,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let heading = |text: &str| Line::styled(text.to_owned(), Style::default().fg(FG).bold());
    let mut lines = vec![
        Line::from(vec![
            Span::styled("Project  ", muted),
            Span::styled(file.project.clone(), Style::default().fg(FG)),
        ]),
        Line::from(vec![
            Span::styled("Folder   ", muted),
            Span::styled(
                format!("{}{}", file.folder, file.on()),
                Style::default().fg(FG),
            ),
        ]),
        Line::from(vec![
            Span::styled("State    ", muted),
            Span::styled(file.summary(), Style::default().fg(FG)),
        ]),
        Line::raw(""),
        Line::raw(state_note(file, icons, trust_key)),
    ];
    if let Some(error) = &file.error {
        lines.push(Line::raw(""));
        lines.push(heading("Error"));
        lines.extend(
            error
                .lines()
                .map(|line| Line::styled(format!("  {line}"), Style::default().fg(RED))),
        );
    }
    lines.push(Line::raw(""));
    lines.push(heading("Agents"));
    if file.agents.is_empty() {
        lines.push(Line::styled("  None declared", muted));
    }
    for agent in &file.agents {
        lines.push(agent_row(file, agent, icons));
        let mut state = agent_state(agent.state).to_owned();
        if let Some(reason) = &agent.reason {
            state.push_str(": ");
            state.push_str(&vendetta_kit::files::reason_label(reason));
        }
        lines.push(Line::styled(format!("      {state}"), muted));
    }
    lines.push(Line::raw(""));
    lines.push(heading("Schedules"));
    if file.schedules.is_empty() {
        lines.push(Line::styled("  None declared", muted));
    }
    for schedule in &file.schedules {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {} ", schedule.id),
                Style::default().fg(FG).bold(),
            ),
            Span::styled(format!("· {}", in_words(schedule)), muted),
        ]));
        lines.push(Line::styled(
            format!("      {}", target(file, schedule)),
            muted,
        ));
    }
    if let Some(note) = &file.note {
        lines.push(Line::raw(""));
        lines.push(heading("Note"));
        lines.push(Line::styled(format!("  {note}"), muted));
    }
    if !file.workflows.is_empty() {
        lines.push(Line::raw(""));
        lines.push(heading("Workflows"));
        for name in &file.workflows {
            let waiting = file
                .pending
                .iter()
                .any(|item| item.kind == "workflow" && item.id == *name);
            lines.push(Line::from(vec![
                Span::styled(format!("  {name} "), Style::default().fg(FG).bold()),
                Span::styled(
                    if waiting {
                        "· waiting for your approval"
                    } else {
                        "· your installed workflow"
                    },
                    muted,
                ),
            ]));
        }
    }
    if !file.pending.is_empty() {
        lines.push(Line::raw(""));
        lines.push(heading("Waiting for your approval"));
        for item in &file.pending {
            match (&item.agent, &item.schedule) {
                (Some(agent), _) => lines.push(agent_row(file, agent, icons)),
                (None, Some(schedule)) => lines.push(schedule_row(file, schedule)),
                (None, None) => {
                    lines.push(Line::styled(format!("  {} {}", item.kind, item.id), muted))
                }
            }
        }
    }
    lines.push(Line::raw(""));
    lines.push(match actions {
        Some(actions) => Line::raw(format!("{trust_key} {actions}, after confirming.")),
        None => Line::styled("Nothing to decide until the file checks.", muted),
    });
    lines.push(Line::styled(
        "Trusting a file lets Vendetta start and keep running what it declares, \
         with later edits applying on their own. Edit the file in its repository; \
         here you only trust, approve, or stop trusting it.",
        muted,
    ));
    lines
}

/// One declared agent: its provider, state mark, name, and reason.
pub(crate) fn agent_line(agent: &Agent, icons: &IconSet) -> Line<'static> {
    let (glyph, color) = icons.badge(&agent.provider);
    let mut spans = vec![Span::styled(
        format!("{glyph} "),
        Style::default().fg(color),
    )];
    if let Some(icon) = agent_icon(agent.state, agent.reason.as_deref()) {
        spans.push(Span::styled(
            format!("{} ", icons.get(icon)),
            Style::default().fg(MUTED),
        ));
    }
    spans.push(Span::styled(
        agent.shown_name().to_owned(),
        Style::default().fg(FG),
    ));
    if let Some(reason) = &agent.reason {
        spans.push(Span::styled(
            format!(" · {}", vendetta_kit::files::reason_label(reason)),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vendetta_ui_common::icons::Icons;

    /// A `project_files` listing as the worker writes it: lead manages a
    /// team that backend is in; web failed uncertainly; one schedule.
    pub(crate) fn listing(folder: &str, state: &str, agents: [&str; 3]) -> Value {
        json!({"files": [{"folder": folder, "project": "shop", "hash": "h1", "state": state,
            "trusted": state != "untrusted",
            "agents": [
                {"id": "lead", "name": "Lead", "state": agents[0], "provider": "claude",
                 "model": "opus", "manages": true},
                {"id": "backend", "name": "Backend", "state": agents[1], "manager": "lead",
                 "provider": "codex", "manages": false},
                {"id": "web", "state": agents[2], "reason": "start_uncertain: never showed",
                 "provider": "omp", "manages": false}],
            "schedules": [{"id": "nightly", "cron": "0 3 * * *", "timezone": "Europe/Athens",
                "agent": "lead", "provider": "claude", "reuse": false}],
            "pending": []}]})
    }

    fn text(confirm: &Confirm) -> String {
        confirm
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_failed_agents_reason_is_in_words_with_what_happened() {
        let icons = IconSet::detect(Icons::Text);
        let files = parse(listing("/p", "trusted", ["running", "running", "failed"])).unwrap();
        let said = "its start was not confirmed: never showed";
        let shown = |line: &Line| -> String {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        };
        let row = shown(&agent_line(&files[0].agents[2], &icons));
        assert!(row.ends_with(&format!("web · {said}")), "{row}");
        let page: Vec<_> = info(&files[0], &icons, "T", None)
            .iter()
            .map(shown)
            .collect();
        assert!(
            page.iter().any(|line| line.ends_with(&format!(": {said}"))),
            "{page:?}"
        );
    }

    #[test]
    fn decisions_list_what_the_listing_says_the_hashed_file_runs() {
        let icons = IconSet::detect(Icons::Text);
        let files = parse(listing("/p", "untrusted", ["untrusted"; 3])).unwrap();
        let file = &files[0];
        assert_eq!(
            file.icon().map(|icon| icon as usize),
            Some(Icon::Untrusted as usize)
        );
        assert_eq!(
            agent_icon("failed", file.agents[2].reason.as_deref()).map(|i| i as usize),
            Some(Icon::Uncertain as usize)
        );
        assert!(startable("paused") && startable("failed") && !startable("running"));
        let confirm = decide(file, None, &icons).unwrap();
        assert_eq!(confirm.decision, Decision::Trust);
        assert_eq!(confirm.hash, "h1");
        let shown = text(&confirm);
        assert!(
            shown.contains("Lead (lead) · Claude · opus · ⚑ manages a team"),
            "{shown}"
        );
        assert!(
            shown.contains("Backend (backend) · Codex · in Lead's team, muted"),
            "{shown}"
        );
        assert!(
            shown.contains("nightly · cron 0 3 * * * Europe/Athens · prompts Lead"),
            "{shown}"
        );
        // Pending items list their own detail, alone when one is chosen.
        let mut trusted = file.clone();
        trusted.state = "trusted";
        trusted.trusted = true;
        trusted.pending = vec![
            Pending::agent(file.agents[2].clone()),
            Pending::schedule(ScheduleStatus {
                id: "deps".into(),
                cron: None,
                at: None,
                timezone: None,
                agent: None,
                provider: "codex".into(),
                reuse: true,
                cwd: Some("/p/backend".into()),
            }),
        ];
        let confirm = decide(&trusted, None, &icons).unwrap();
        assert_eq!(
            confirm.decision,
            Decision::Approve(vec![
                ("agent".into(), "web".into()),
                ("schedule".into(), "deps".into())
            ])
        );
        let shown = text(&confirm);
        assert!(shown.contains("web (web) · OMP"), "{shown}");
        assert!(
            shown.contains("deps · run now only · the same Codex agent in /p/backend"),
            "{shown}"
        );
        assert!(!shown.contains("Lead (lead)"), "{shown}");
        let confirm = decide(&trusted, Some(("schedule", "deps")), &icons).unwrap();
        assert_eq!(
            confirm.decision,
            Decision::Approve(vec![("schedule".into(), "deps".into())])
        );
        // A pending item without its detail is refused, not guessed at.
        trusted.pending[0].agent = None;
        assert!(
            decide(&trusted, None, &icons)
                .unwrap_err()
                .contains("without what it starts")
        );
        trusted.pending.clear();
        assert_eq!(
            decide(&trusted, None, &icons).unwrap().decision,
            Decision::Untrust
        );
        // One that does not check: never trusted; its trusted folder untrusted.
        let mut invalid = file.clone();
        invalid.error = Some("unknown key".into());
        assert!(
            decide(&invalid, None, &icons)
                .unwrap_err()
                .contains("unknown key")
        );
        invalid.state = "invalid";
        invalid.trusted = true;
        assert_eq!(
            decide(&invalid, None, &icons).unwrap().decision,
            Decision::Untrust
        );
        assert!(decide(&invalid, Some(("agent", "web")), &icons).is_err());
    }

    #[test]
    fn a_listing_reads_back_strictly() {
        let good = listing("/p", "trusted", ["running", "paused", "failed"]);
        assert!(parse(good.clone()).is_ok());
        let mut unknown = good.clone();
        unknown["files"][0]["agents"][0]["colour"] = json!("red");
        assert!(parse(unknown).unwrap_err().contains("colour"));
        let mut state = good.clone();
        state["files"][0]["agents"][1]["state"] = json!("sleeping");
        assert!(parse(state).unwrap_err().contains("sleeping"));
        let mut missing = good;
        missing["files"][0]["agents"][2]
            .as_object_mut()
            .unwrap()
            .remove("provider");
        assert!(parse(missing).unwrap_err().contains("provider"));
    }
}
