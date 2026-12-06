//! People, sandbox projects, jobs, and shares,
//! as both apps word them (docs/app-protocol.md, "People", "Container
//! projects", "Shares"), following the iOS kit.
use crate::fold;

/// A shared chat's composer note while the sharer's Vendetta does not answer;
/// none for one's own chat or a reachable sharer.
#[cfg_attr(feature = "ffi", uniffi::export(name = "sharing_composer_note"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sharingComposerNote))]
pub fn composer_note(by: &str, linked: bool) -> Option<String> {
    (!linked).then(|| format!("{by}'s Vendetta is not reachable. What shows is the last it sent."))
}

/// "Shared by Georgi".
pub fn shared_label(by: &str) -> String {
    format!("Shared by {by}")
}

/// "Georgi's Vendetta is not reachable", while it is not.
#[cfg_attr(feature = "ffi", uniffi::export(name = "sharing_state_note"))]
pub fn shared_state_note(by: &str, linked: bool) -> Option<String> {
    (!linked).then(|| format!("{by}'s Vendetta is not reachable"))
}

#[cfg_attr(feature = "ffi", uniffi::export(name = "sharing_accessibility"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sharingAccessibility))]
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
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sharingAllows))]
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
#[cfg_attr(feature = "ffi", uniffi::export(name = "sharing_job_title"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sharingJobTitle))]
pub fn job_title(kind: &str, target: &str) -> String {
    match kind {
        "people_add" => format!("Adding {target}"),
        "people_update" if target.is_empty() || target == "all" => "Updating everyone".to_owned(),
        "people_update" => format!("Updating {target}"),
        "people_remove" | "project_remove" => format!("Removing {target}"),
        "project_create" => format!("Creating {target}"),
        "sandbox_recreate" => format!("Recreating {target}"),
        "sandboxes_update" => "Updating the sandboxes".to_owned(),
        "project_clone" => format!("Cloning {target}"),
        "host_create" => format!("Making {target}"),
        "host_start" => format!("Starting {target}"),
        "host_stop" => format!("Stopping {target}"),
        "host_update" => format!("Updating {target}"),
        "host_destroy" => format!("Destroying {target}"),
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
#[cfg_attr(feature = "ffi", uniffi::export(name = "sharing_address_shown"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sharingAddressShown))]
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

/// A sandbox project's state in words.
pub fn sandbox_project_state_label(state: &str) -> &'static str {
    match state {
        "running" => "Running",
        "stopped" => "Stopped",
        "unavailable" => "Unavailable",
        "absent" => "Not finished",
        "updating" => "Updating",
        "starting" => "Starting",
        _ => "Not reachable",
    }
}

/// The words of a start (`starting`) or stop the sandbox panel asked for.
pub fn sandbox_change_label(change: &str) -> &'static str {
    if change == "starting" {
        "Starting…"
    } else {
        "Stopping…"
    }
}

/// Whether the listed state shows the change done. A sandbox being stopped
/// reads unreachable first, as its link ends: still stopping.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_change_settled(change: &str, state: &str) -> bool {
    if change == "starting" {
        matches!(state, "running" | "unavailable")
    } else {
        matches!(state, "stopped" | "absent" | "unavailable")
    }
}

/// The state the sandbox panel shows: a change it asked for until it settles,
/// else the listed state.
pub fn sandbox_shown_state(state: &str, change: Option<&str>) -> &'static str {
    match change {
        Some(change) if !sandbox_change_settled(change, state) => sandbox_change_label(change),
        _ => sandbox_project_state_label(state),
    }
}

/// The error worth showing beside the state: none while a change settles or
/// the sandbox is being made again, and none for a link that merely ended,
/// which the state already says.
pub fn sandbox_shown_error<'a>(
    state: &str,
    error: Option<&'a str>,
    change: Option<&str>,
) -> Option<&'a str> {
    let error = error.filter(|error| !error.is_empty())?;
    if state == "updating" {
        return None;
    }
    if change.is_some_and(|change| !sandbox_change_settled(change, state)) {
        return None;
    }
    if state == "unreachable" && fold::fold(error).contains("channel closed") {
        return None;
    }
    Some(error)
}

/// What the sandbox panel offers in a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitSandboxOffers {
    pub start: bool,
    pub stop: bool,
    pub fetch: bool,
}

/// What the sandbox panel offers in a state: Start, Stop, and Fetch. One
/// never finished has no sandbox to start.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_offers(state: &str) -> KitSandboxOffers {
    KitSandboxOffers {
        start: state == "stopped",
        stop: matches!(state, "running" | "unreachable"),
        fetch: matches!(state, "running" | "stopped"),
    }
}

/// Where a sandbox project came from, in words.
pub fn sandbox_origin_label(origin: &str) -> &'static str {
    match origin {
        "new" => "New repository",
        "clone" => "Cloned",
        "attached" => "Another Vendetta's sandbox",
        _ => "Existing folder",
    }
}

/// A folder's last part, as an existing project's sandbox is named from it.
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
        "This host is out of disk space."
    } else {
        "Making the project didn't work."
    }
}

/// Simple mode's confirmation of updating a sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitConfirm {
    pub title: String,
    pub message: String,
    pub button: String,
}

/// Simple mode's confirmation of updating a sandbox: its title, message, and button.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_update_confirm(project: &str, running: bool) -> KitConfirm {
    let lead = if running {
        "It stops first, so its agents end. "
    } else {
        ""
    };
    KitConfirm {
        title: format!("Update {project}?"),
        message: format!(
            "{lead}It starts again with the new version, keeping its conversations and files."
        ),
        button: if running { "Stop and Update" } else { "Update" }.to_owned(),
    }
}

/// What a share gives, for the share sheet.
pub const SHARE_SUMMARY: &str = "They see every chat of this project, now and later, and can prompt, answer, interrupt, resume, and start agents in it. Stopping, deleting, and its container stay yours.";

/// Said in place of Share for a host project.
pub const ONLY_SANDBOXES: &str = "Only sandbox projects can be shared.";
