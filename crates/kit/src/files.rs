//! A project's `vendetta.toml` as both apps word it (docs/project-file.md):
//! its state and what it needs from the owner, its agents, schedules, and
//! what waits for approval, and cron timings in words. As the iOS kit did it.
use serde::Serialize;
use vendetta_app_wire::{
    DeclaredAgent, DeclaredState, FileSchedule, Harness, PendingItem, ProjectFile, ProjectFileState,
};

pub fn file_state_label(state: ProjectFileState) -> &'static str {
    match state {
        ProjectFileState::Untrusted => "Not trusted",
        ProjectFileState::Invalid => "Invalid",
        ProjectFileState::Missing => "Missing",
        ProjectFileState::Trusted => "Trusted",
    }
}

pub fn declared_state_label(state: DeclaredState) -> &'static str {
    match state {
        DeclaredState::Running => "Running",
        DeclaredState::Starting => "Starting",
        DeclaredState::Waiting => "Waiting to start",
        DeclaredState::Paused => "Paused",
        DeclaredState::IdleStopped => "Stopped while idle",
        DeclaredState::Failed => "Failed",
        DeclaredState::Superseded => "Superseded",
        DeclaredState::AwaitingApproval => "Awaiting approval",
        DeclaredState::Untrusted => "Not trusted",
    }
}

/// Why a declared agent failed: the worker's code in words, and what happened
/// where it says that too (`crash_loop: it exited soon after starting`). Any
/// other reason is as the worker words it.
pub fn reason_label(reason: &str) -> String {
    let (code, detail) = match reason.split_once(": ") {
        Some((code, detail)) => (code, Some(detail)),
        None => (reason, None),
    };
    let words = match code {
        "crash_loop" => "kept exiting",
        "start_uncertain" => "its start was not confirmed",
        "conversation_gone" => "its conversation is gone",
        _ => return reason.to_owned(),
    };
    match detail {
        Some(detail) => format!("{words}: {detail}"),
        None => words.to_owned(),
    }
}

/// A chat's declaration while it is paused, idle-stopped, or failed, in
/// words; none while it runs as declared.
pub fn declared_line(paused: bool, idle_stopped: bool, failed: Option<&str>) -> Option<String> {
    match failed {
        Some(failed) => Some(format!("Failed · {}", reason_label(failed))),
        None if paused => Some("Paused".to_owned()),
        None => idle_stopped.then(|| "Stopped while idle".to_owned()),
    }
}

/// Whether the worker refused a trust or approval because the file changed since it was shown.
pub fn changed(message: &str) -> bool {
    message.starts_with("changed")
}

pub const CHANGED_MESSAGE: &str = "vendetta.toml changed since it was shown. Look at it again.";

pub fn agent_title(agent: &DeclaredAgent) -> &str {
    agent
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&agent.id)
}

/// Its state in words, with why where the worker says.
pub fn agent_detail(agent: &DeclaredAgent) -> String {
    let label = declared_state_label(agent.state);
    match &agent.reason {
        Some(reason) => format!("{label} · {}", reason_label(reason)),
        None => label.to_owned(),
    }
}

/// What it runs with: its provider, model, effort, and whether it leads a team.
pub fn agent_setup(agent: &DeclaredAgent) -> String {
    let mut parts: Vec<&str> = vec![&agent.provider];
    parts.extend(agent.model.as_deref());
    parts.extend(agent.effort.as_deref());
    if agent.manages {
        parts.push("manages a team");
    }
    parts.join(" · ")
}

/// When it runs, whom it prompts, and where.
pub fn schedule_run(schedule: &FileSchedule) -> String {
    let mut parts = vec![match (&schedule.cron, &schedule.at) {
        (Some(cron), _) => match &schedule.timezone {
            Some(zone) => format!("cron {cron} ({zone})"),
            None => format!("cron {cron}"),
        },
        (None, Some(at)) => format!("once at {at}"),
        (None, None) => "run by hand or webhook".to_owned(),
    }];
    match &schedule.agent {
        Some(agent) => parts.push(format!("prompts {agent}")),
        None => {
            parts.push(
                if schedule.reuse {
                    "same agent each run"
                } else {
                    "new agent each run"
                }
                .to_owned(),
            );
            parts.push(schedule.provider.clone());
            if let Some(cwd) = &schedule.cwd {
                parts.push(format!("in {cwd}"));
            }
        }
    }
    parts.join(" · ")
}

/// When it runs in words, with the raw timing: "Daily at 10:30,
/// Europe/Athens (30 10 * * *)". A cron without a timezone runs in UTC.
pub fn schedule_when(schedule: &FileSchedule) -> String {
    if let Some(cron) = &schedule.cron {
        let zone = schedule
            .timezone
            .as_deref()
            .unwrap_or("UTC (no timezone given)");
        return format!("{}, {zone} ({cron})", cron_words(cron));
    }
    if let Some(at) = &schedule.at {
        return match &schedule.timezone {
            Some(zone) => format!("Once at {at}, {zone}"),
            None => format!("Once at {at}"),
        };
    }
    "On demand: run now and webhooks only".to_owned()
}

/// Whom it prompts: a declared agent, or a provider's new or reused agent.
pub fn schedule_target(harnesses: &[Harness], schedule: &FileSchedule) -> String {
    if let Some(agent) = &schedule.agent {
        return format!("Prompts declared agent {agent}, while it runs");
    }
    let name = crate::words::provider_name(harnesses, &schedule.provider);
    if schedule.reuse {
        format!("{name}, the same conversation each run")
    } else {
        format!("A new {name} agent each run")
    }
}

/// What a file needs from the owner, most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    /// It checks and waits for the owner to trust its project.
    Trust,
    /// It doesn't check.
    Invalid,
    /// Trusted, with agents or schedules added since that wait for approval.
    Approval,
}

impl Need {
    pub fn tag(self) -> &'static str {
        match self {
            Need::Trust => "trust?",
            Need::Invalid => "toml invalid",
            Need::Approval => "approve?",
        }
    }

    pub fn spoken(self) -> &'static str {
        match self {
            Need::Trust => {
                "Its vendetta.toml waits for you to trust the project; nothing in it runs until then"
            }
            Need::Invalid => "Its vendetta.toml does not check; nothing changed from it",
            Need::Approval => {
                "Its vendetta.toml added agents or schedules that wait for your approval"
            }
        }
    }
}

/// What a file needs from the owner; none when nothing.
pub fn need(file: &ProjectFile) -> Option<Need> {
    if file.state == ProjectFileState::Untrusted && file.error.is_none() {
        Some(Need::Trust)
    } else if file.error.is_some() {
        Some(Need::Invalid)
    } else if file.state == ProjectFileState::Trusted && !file.pending.is_empty() {
        Some(Need::Approval)
    } else {
        None
    }
}

/// The most pressing need among a project's files: trust, then a broken file, then approvals.
pub fn most_pressing(needs: impl IntoIterator<Item = Need>) -> Option<Need> {
    let needs: Vec<Need> = needs.into_iter().collect();
    [Need::Trust, Need::Invalid, Need::Approval]
        .into_iter()
        .find(|need| needs.contains(need))
}

/// Its state on one line, as the folded section shows it.
pub fn state_line(file: &ProjectFile) -> String {
    let state = match file.state {
        ProjectFileState::Untrusted if file.error.is_some() => "Untrusted, invalid",
        ProjectFileState::Untrusted => "Waiting for trust",
        other => file_state_label(other),
    };
    match file.pending.len() {
        0 => state.to_owned(),
        count => format!("{state} · {count} awaiting approval"),
    }
}

/// What the owner should know about the file, under its state.
pub fn note(file: &ProjectFile) -> &'static str {
    match file.state {
        ProjectFileState::Untrusted if file.error.is_none() => {
            "Nothing in it runs until you trust this project."
        }
        ProjectFileState::Untrusted => {
            "It doesn't check, so it can't be trusted yet. Fix the file first."
        }
        ProjectFileState::Invalid => {
            "It doesn't check, so nothing changed from it. What it declared runs on as it was."
        }
        ProjectFileState::Missing => "It's gone or empty. What it declared runs on as it was.",
        ProjectFileState::Trusted if file.pending.is_empty() => {
            "Its agents always run, and its schedules run."
        }
        ProjectFileState::Trusted => "Added since you trusted it, waiting for you:",
    }
}

/// An agent's run and the team it joins.
pub fn agent_run(file: &ProjectFile, agent: &DeclaredAgent) -> String {
    let mut parts = vec![agent_setup(agent)];
    if let Some(manager) = &agent.manager {
        let declared = file
            .agents
            .iter()
            .chain(file.pending.iter().filter_map(|item| item.agent.as_ref()))
            .find(|a| &a.id == manager);
        parts.push(format!(
            "in {}'s team",
            declared.map_or(manager.as_str(), agent_title)
        ));
    }
    parts.join(" · ")
}

/// A pending item as listed: an agent by its name.
pub fn pending_label(item: &PendingItem) -> String {
    match &item.agent {
        Some(agent) => format!("Agent {}", agent_title(agent)),
        None if item.kind == "schedule" => format!("Schedule {}", item.id),
        None if item.kind == "workflow" => format!("Workflow {}", item.id),
        None => format!("{} {}", item.kind, item.id),
    }
}

/// What a workflow a file names does.
const WORKFLOW_RUN: &str = "applies to its agents";

/// What approving an item starts or schedules.
pub fn pending_run(file: &ProjectFile, item: &PendingItem) -> String {
    match (&item.agent, &item.schedule) {
        (Some(agent), _) => agent_run(file, agent),
        (None, Some(schedule)) => schedule_run(schedule),
        (None, None) if item.kind == "workflow" => WORKFLOW_RUN.into(),
        (None, None) => String::new(),
    }
}

/// One line for an item: its label and run.
pub fn pending_summary(file: &ProjectFile, item: &PendingItem) -> String {
    let run = pending_run(file, item);
    if run.is_empty() {
        pending_label(item)
    } else {
        format!("{}: {run}", pending_label(item))
    }
}

/// Exactly what trusting starts, schedules, and applies, one line each.
pub fn trust_summary(file: &ProjectFile) -> Vec<String> {
    let agents = file
        .agents
        .iter()
        .filter(|agent| agent.state != DeclaredState::Superseded)
        .map(|agent| format!("Agent {}: {}", agent_title(agent), agent_run(file, agent)));
    let schedules = file
        .schedules
        .iter()
        .map(|schedule| format!("Schedule {}: {}", schedule.id, schedule_run(schedule)));
    let workflows = file
        .workflows
        .iter()
        .map(|name| format!("Workflow {name}: {WORKFLOW_RUN}"));
    agents.chain(schedules).chain(workflows).collect()
}

pub const TRUST_NOTE: &str = "Trusting a project lets its vendetta.toml start agents and run schedules on this host. The file is edited in its repository, not here.";

const WEEKDAYS: [&str; 7] = [
    "Sundays",
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn number(field: &str) -> Option<u64> {
    (!field.is_empty() && field.bytes().all(|b| b.is_ascii_digit()))
        .then(|| field.parse().ok())
        .flatten()
}

fn step(field: &str) -> Option<&str> {
    field.strip_prefix("*/").filter(|n| number(n).is_some())
}

fn pad(field: &str) -> String {
    format!("{field:0>2}")
}

fn ordinal(n: u64) -> String {
    let suffix = if (11..=13).contains(&(n % 100)) {
        "th"
    } else {
        ["th", "st", "nd", "rd"]
            .get(n as usize % 10)
            .copied()
            .unwrap_or("th")
    };
    format!("{n}{suffix}")
}

/// A day-of-week field in words: "Mondays", "Weekdays", "Mondays and Thursdays".
fn weekdays(field: &str) -> Option<String> {
    let mut days = [false; 7];
    for part in field.split(',') {
        let bounds: Vec<&str> = part.split('-').collect();
        if !(1..=2).contains(&bounds.len()) || bounds.iter().any(|b| b.chars().count() != 1) {
            return None;
        }
        let (from, to) = (number(bounds[0])?, number(bounds[bounds.len() - 1])?);
        if from > 7 || to > 7 || to < from {
            return None;
        }
        for day in from..=to {
            days[day as usize % 7] = true;
        }
    }
    let mut sorted: Vec<usize> = (0..7).filter(|d| days[*d]).collect();
    sorted.sort_by_key(|d| (d + 6) % 7);
    if sorted.len() == 7 {
        return Some("Daily".to_owned());
    }
    if sorted.len() == 5 && (1..=5).all(|d| days[d]) {
        return Some("Weekdays".to_owned());
    }
    if sorted.len() == 2 && days[0] && days[6] {
        return Some("Weekends".to_owned());
    }
    let names: Vec<&str> = sorted.iter().map(|d| WEEKDAYS[*d]).collect();
    Some(match names.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    })
}

/// A five-field cron in words for the common patterns ("Daily at 10:30",
/// "Every 15 minutes"), others as "On cron".
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn cron_words(cron: &str) -> String {
    let on_cron = || "On cron".to_owned();
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields[..] else {
        return on_cron();
    };
    if hour == "*" && day == "*" && month == "*" && weekday == "*" {
        if minute == "*" {
            return "Every minute".to_owned();
        }
        if let Some(every) = step(minute) {
            return if every == "1" {
                "Every minute".to_owned()
            } else {
                format!("Every {every} minutes")
            };
        }
        return match number(minute) {
            Some(0) => "Hourly".to_owned(),
            Some(_) => format!("Hourly at :{}", pad(minute)),
            None => on_cron(),
        };
    }
    if number(minute).is_none() {
        return on_cron();
    }
    if let Some(hours) = step(hour)
        && day == "*"
        && month == "*"
        && weekday == "*"
    {
        return format!("Every {hours} hours at :{}", pad(minute));
    }
    if number(hour).is_none() {
        return on_cron();
    }
    let time = format!("{}:{}", pad(hour), pad(minute));
    if day == "*" && month == "*" {
        let days = if weekday == "*" {
            Some("Daily".to_owned())
        } else {
            weekdays(weekday)
        };
        return days.map_or_else(on_cron, |days| format!("{days} at {time}"));
    }
    if let Some(d) = number(day)
        && weekday == "*"
    {
        if month == "*" {
            return format!("Monthly on the {} at {time}", ordinal(d));
        }
        if let Some(m) = number(month).filter(|m| (1..=12).contains(m)) {
            return format!("Yearly on {} {d} at {time}", MONTHS[m as usize - 1]);
        }
    }
    on_cron()
}

/// Everything both apps show of one file, worked out once.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileView {
    pub state_line: String,
    pub state_label: &'static str,
    pub note: &'static str,
    pub need: Option<Need>,
    pub can_trust: bool,
    pub can_untrust: bool,
    pub needs_owner: bool,
    pub trust_summary: Vec<String>,
    pub agents: Vec<AgentView>,
    pub schedules: Vec<ScheduleView>,
    pub pending: Vec<PendingView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AgentView {
    pub title: String,
    pub label: &'static str,
    pub detail: String,
    pub setup: String,
    pub run: String,
    pub startable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScheduleView {
    pub run: String,
    pub when: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PendingView {
    pub key: String,
    pub label: String,
    pub run: String,
    pub summary: String,
}

pub fn view(harnesses: &[Harness], file: &ProjectFile) -> FileView {
    FileView {
        state_line: state_line(file),
        state_label: file_state_label(file.state),
        note: note(file),
        need: need(file),
        can_trust: !file.trusted && file.error.is_none(),
        can_untrust: file.trusted,
        needs_owner: file.state != ProjectFileState::Trusted || !file.pending.is_empty(),
        trust_summary: trust_summary(file),
        agents: file
            .agents
            .iter()
            .map(|agent| AgentView {
                title: agent_title(agent).to_owned(),
                label: declared_state_label(agent.state),
                detail: agent_detail(agent),
                setup: agent_setup(agent),
                run: agent_run(file, agent),
                startable: matches!(
                    agent.state,
                    DeclaredState::Paused | DeclaredState::IdleStopped | DeclaredState::Failed
                ),
            })
            .collect(),
        schedules: file
            .schedules
            .iter()
            .map(|schedule| ScheduleView {
                run: schedule_run(schedule),
                when: schedule_when(schedule),
                target: schedule_target(harnesses, schedule),
            })
            .collect(),
        pending: file
            .pending
            .iter()
            .map(|item| PendingView {
                key: format!("{}:{}", item.kind, item.id),
                label: pending_label(item),
                run: pending_run(file, item),
                summary: pending_summary(file, item),
            })
            .collect(),
    }
}
