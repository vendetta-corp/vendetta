//! People, container projects, jobs, shares, and the Claude login's report,
//! as both apps word them (docs/app-protocol.md, "People", "Container
//! projects", "Shares"), following the iOS kit.
use crate::{fold, words};

/// A shared chat's composer note while the sharer's Muxscope does not answer;
/// none for one's own chat or a reachable sharer.
pub fn composer_note(by: &str, linked: bool) -> Option<String> {
    (!linked).then(|| format!("{by}'s Muxscope is not reachable. What shows is the last it sent."))
}

/// "Shared by Georgi".
pub fn shared_label(by: &str) -> String {
    format!("Shared by {by}")
}

/// "Georgi's Muxscope is not reachable", while it is not.
pub fn shared_state_note(by: &str, linked: bool) -> Option<String> {
    (!linked).then(|| format!("{by}'s Muxscope is not reachable"))
}

pub fn shared_accessibility(by: &str, linked: bool) -> String {
    match shared_state_note(by, linked) {
        Some(note) => format!("Shared by {by}, {note}"),
        None => shared_label(by),
    }
}

/// A link's state in words.
pub fn peer_state_label(state: &str) -> &'static str {
    if state == "linked" {
        "Linked"
    } else {
        "Not reachable"
    }
}

/// Whether this person may do `action` in a chat: everything in their own; in
/// a shared one, driving it (prompts, answers, interrupts, commands, `/photo`,
/// resuming, starting agents) while the sharer answers, and their own mute,
/// pins, status, and terminal; never what stays the sharer's.
pub fn allows(shared: Option<bool>, action: &str) -> bool {
    let Some(linked) = shared else {
        return true;
    };
    match action {
        "send" | "answer" | "interrupt" | "commands" | "photo" | "resume" | "create" | "voice" => {
            linked
        }
        "mute" | "unmute" | "pin" | "unpin" | "status" | "terminal" | "open" => true,
        _ => false,
    }
}

/// What a job does, as its row says: "Adding Ana", "Updating everyone".
pub fn job_title(kind: &str, target: &str) -> String {
    match kind {
        "instance_add" => format!("Adding {target}"),
        "instance_update" if target.is_empty() || target == "all" => "Updating everyone".to_owned(),
        "instance_update" => format!("Updating {target}"),
        "instance_remove" | "project_remove" => format!("Removing {target}"),
        "project_create" => format!("Creating {target}"),
        "machine_recreate" => format!("Recreating {target}"),
        _ => target.to_owned(),
    }
}

/// A job step's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Done,
    Running,
    Failed,
    Waiting,
}

impl StepStatus {
    pub fn name(self) -> &'static str {
        match self {
            StepStatus::Done => "done",
            StepStatus::Running => "running",
            StepStatus::Failed => "failed",
            StepStatus::Waiting => "waiting",
        }
    }
}

/// Each step's status in order: done before the current one, the current one
/// running, failed, or done, and the rest waiting. A running job with no step
/// yet is starting: every step waits; a failed one failed at its first.
pub fn job_steps(steps: &[&str], step: Option<&str>, state: &str) -> Vec<StepStatus> {
    let count = steps.len() as i64;
    let at = match step.and_then(|step| steps.iter().position(|s| *s == step)) {
        Some(index) => index as i64,
        None if state == "done" => count - 1,
        None if step.is_none() && state == "running" => -1,
        None => 0,
    };
    (0..count)
        .map(|index| {
            if index < at || state == "done" {
                StepStatus::Done
            } else if index == at {
                if state == "failed" {
                    StepStatus::Failed
                } else {
                    StepStatus::Running
                }
            } else {
                StepStatus::Waiting
            }
        })
        .collect()
}

/// A step's words: its label when the server gave one, else its name.
pub fn step_label<'a>(steps: &[&'a str], labels: &[&'a str], index: usize) -> &'a str {
    labels.get(index).copied().unwrap_or(steps[index])
}

/// The step a job is on in words, or "Starting" before the first.
pub fn step_text(step_label: Option<&str>) -> &str {
    step_label.unwrap_or("Starting")
}

/// A person's row's second line: up or down, current or behind, and their
/// state while it is not ready.
pub fn instance_status(worker_running: bool, linked: bool, current: bool, state: &str) -> String {
    let up = if worker_running && linked {
        "Up"
    } else if worker_running {
        "Not reachable"
    } else {
        "Worker down"
    };
    let mut parts = vec![
        up,
        if current {
            "Current"
        } else {
            "Update available"
        },
    ];
    if state != "ready" {
        parts.push(state);
    }
    parts.join(" · ")
}

/// A tailnet address's sentence, led by what to do while it waits for approval.
pub fn address_shown(state: &str, note: &str) -> String {
    if state == "waiting" {
        format!("Waiting for approval. {note}")
    } else {
        note.to_owned()
    }
}

/// Whether a name typed for a new person is someone's already: any of
/// `taken`, ignoring case and diacritics.
pub fn person_name_taken(typed: &str, taken: &[&str]) -> bool {
    let name = typed.trim_matches(|c| c == ' ' || c == '\t');
    if name.is_empty() {
        return false;
    }
    let name = fold::fold(name);
    taken.iter().any(|other| fold::fold(other) == name)
}

/// A container project's state in words.
pub fn container_state_label(state: &str) -> &'static str {
    match state {
        "running" => "Running",
        "stopped" => "Stopped",
        "unavailable" => "Unavailable",
        "absent" => "Not finished",
        _ => "Not reachable",
    }
}

/// The words of a start (`starting`) or stop the machine panel asked for.
pub fn machine_change_label(change: &str) -> &'static str {
    if change == "starting" {
        "Starting…"
    } else {
        "Stopping…"
    }
}

/// Whether the listed state shows the change done. A machine being stopped
/// reads unreachable first, as its link ends: still stopping.
pub fn machine_change_settled(change: &str, state: &str) -> bool {
    if change == "starting" {
        matches!(state, "running" | "unavailable")
    } else {
        matches!(state, "stopped" | "absent" | "unavailable")
    }
}

/// The state the machine panel shows: a change it asked for until it settles,
/// else the listed state.
pub fn machine_shown_state(state: &str, change: Option<&str>) -> &'static str {
    match change {
        Some(change) if !machine_change_settled(change, state) => machine_change_label(change),
        _ => container_state_label(state),
    }
}

/// The error worth showing beside the state: none while a change settles, and
/// none for a link that merely ended, which the state already says.
pub fn machine_shown_error<'a>(
    state: &str,
    error: Option<&'a str>,
    change: Option<&str>,
) -> Option<&'a str> {
    let error = error.filter(|error| !error.is_empty())?;
    if change.is_some_and(|change| !machine_change_settled(change, state)) {
        return None;
    }
    if state == "unreachable" && fold::fold(error).contains("channel closed") {
        return None;
    }
    Some(error)
}

/// What the machine panel offers in a state: Start, Stop, and Fetch. One
/// never finished has no machine to start.
pub fn machine_offers(state: &str) -> (bool, bool, bool) {
    (
        state == "stopped",
        matches!(state, "running" | "unreachable"),
        matches!(state, "running" | "stopped"),
    )
}

/// Where a container project came from, in words.
pub fn container_origin_label(origin: &str) -> &'static str {
    match origin {
        "new" => "New repository",
        "clone" => "Cloned",
        _ => "Existing folder",
    }
}

/// A folder's last part, as an existing project's machine is named from it.
pub fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// A failed job in plain words, for Simple mode: what went wrong, without the
/// step's command and output.
pub fn plain_job_failure(kind: &str, error: &str) -> &'static str {
    if kind != "project_create" {
        return "That didn't work.";
    }
    let error = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| error.contains(word));
    if has(&[
        "not found",
        "could not read username",
        "authentication failed",
        "403",
        "401",
    ]) {
        "That repository wasn't found, or you can't reach it."
    } else if has(&["already exists"]) {
        "A project with that name already exists."
    } else if has(&["no space left"]) {
        "This computer is out of disk space."
    } else {
        "Making the project didn't work."
    }
}

/// Simple mode's confirmation of updating a machine: its title, message, and button.
pub fn machine_update_confirm(project: &str, running: bool) -> (String, String, &'static str) {
    let lead = if running {
        "It stops first, so its agents end. "
    } else {
        ""
    };
    (
        format!("Update {project}?"),
        format!("{lead}It starts again with the new version, keeping its conversations and files."),
        if running { "Stop and Update" } else { "Update" },
    )
}

/// What a share gives, for the share sheet.
pub const SHARE_SUMMARY: &str = "They see every chat of this project, now and later, and can prompt, answer, interrupt, resume, and start agents in it. Stopping, deleting, and the machine stay yours.";

/// Said in place of Share for a host project.
pub const ONLY_CONTAINERS: &str = "Only container projects can be shared.";

/// A Claude login target's name: "groceries", "Ana", or "Ana · garden", with
/// the person's display name.
pub fn login_target_title(id: &str, person: Option<&str>, machine: Option<&str>) -> String {
    match (person, machine) {
        (Some(person), Some(machine)) => format!("{person} · {machine}"),
        (Some(person), None) => person.to_owned(),
        (None, Some(machine)) => machine.to_owned(),
        (None, None) => id.to_owned(),
    }
}

/// A Claude login target's state in words; one the kit does not know, capitalized.
pub fn login_state_label(state: &str) -> String {
    match state {
        "waiting" => "Waiting".to_owned(),
        "ready" => "Ready".to_owned(),
        "active" => "Active".to_owned(),
        "refused" => "Refused a connection".to_owned(),
        "error" => "Error".to_owned(),
        other => words::capitalized(other),
    }
}

/// Whether a target's state is trouble worth showing as such.
pub fn login_trouble(state: &str) -> bool {
    matches!(state, "refused" | "error")
}

/// "42 requests · 120k in · 8k out", once it was used.
pub fn login_usage(requests: i64, input: i64, output: i64) -> Option<String> {
    (requests > 0).then(|| {
        format!(
            "{requests} request{} · {} in · {} out",
            if requests == 1 { "" } else { "s" },
            words::tokens(input),
            words::tokens(output)
        )
    })
}

/// The Claude login source as the proxy reports it.
pub struct LoginSource<'a> {
    /// The proxy is not running.
    pub unavailable: bool,
    /// Whether the admin's login is there; none when unknown.
    pub present: Option<bool>,
    pub expires_ms: Option<i64>,
    pub refreshed_ms: Option<i64>,
    /// `ok`, `running`, `failed`, or none when it never ran.
    pub refresh: Option<&'a str>,
}

/// The source's line: "Expires in 3h 20m · refreshed 2h ago", or what is wrong.
pub fn login_source_line(source: &LoginSource, now_ms: i64) -> String {
    if source.unavailable {
        return "The Claude proxy is not running.".to_owned();
    }
    match source.present {
        Some(true) => {}
        Some(false) => return "Not logged in. Run /login in your own Claude.".to_owned(),
        None => return "Unknown".to_owned(),
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(expires) = source.expires_ms {
        parts.push(if expires <= now_ms {
            "Expired".to_owned()
        } else {
            format!("Expires in {}", words::countdown(expires, now_ms))
        });
    }
    match source.refresh {
        Some("running") => parts.push("refreshing".to_owned()),
        Some("failed") => parts.push("refresh failed: run /login in your own Claude".to_owned()),
        _ => {
            if let Some(refreshed) = source.refreshed_ms.filter(|ms| *ms > 0) {
                let ago = words::ago(refreshed, now_ms);
                parts.push(if ago == "now" {
                    "refreshed just now".to_owned()
                } else {
                    format!("refreshed {ago} ago")
                });
            }
        }
    }
    if parts.is_empty() {
        "Logged in".to_owned()
    } else {
        parts.join(" · ")
    }
}
