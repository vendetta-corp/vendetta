//! Native Vendetta schedules and their runs, read from the scheduler's records
//! as the iOS kit read them, and worded for both apps.
use crate::clock;
use serde::Serialize;
use serde_json::Value;
use vendetta_app_wire::Harness;

/// A run's outcome in words. A sent prompt is not the agent finishing the work.
#[cfg_attr(feature = "ffi", uniffi::export(name = "schedule_run_label"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = scheduleRunLabel))]
pub fn run_label(status: &str) -> String {
    match status {
        "succeeded" | "submitted" => "Prompt sent".to_owned(),
        "suppressed" => "Skipped".to_owned(),
        "failed" => "Failed".to_owned(),
        "uncertain" => "Outcome unknown".to_owned(),
        other => title_case(other),
    }
}

/// Each word's first letter uppercased and the rest lowercased, as Foundation's `capitalized`.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = !c.is_alphanumeric();
    }
    out
}

/// A failed or uncertain run blocks further runs until the owner acknowledges it.
pub fn run_troubled(status: &str) -> bool {
    matches!(status, "failed" | "uncertain")
}

/// Whom each run prompts: `new`, `reuse`, or `session`, in words.
pub fn target_label(target: &str) -> &'static str {
    match target {
        "reuse" => "Same agent each time",
        "session" => "Resume one",
        _ => "New each time",
    }
}

/// The harnesses a target can start or prompt, in the worker's order: `new`
/// the launchable ones, `reuse` those that also keep transcripts, `session`
/// every one.
pub fn target_providers(harnesses: &[Harness], target: &str) -> Vec<String> {
    harnesses
        .iter()
        .filter(|harness| match target {
            "session" => true,
            "reuse" => {
                harness.launchable && harness.capabilities.iter().any(|c| c == "transcripts")
            }
            _ => harness.launchable,
        })
        .map(|harness| harness.id.clone())
        .collect()
}

fn s(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// A schedule as both apps show it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    /// The file's id for one a project file declares, else its own.
    pub title: String,
    pub cron: Option<String>,
    pub at: Option<String>,
    /// No time of its own: it runs only by hand or by a webhook.
    pub on_demand: bool,
    pub timezone: Option<String>,
    pub provider: Option<String>,
    pub session_id: Option<String>,
    /// `new`, `reuse`, or `session`.
    pub target: &'static str,
    pub session_file: Option<String>,
    pub cwd: String,
    pub tmux_session: String,
    pub prompt: String,
    pub enabled: bool,
    pub recovery_needed: bool,
    pub last_status: Option<String>,
    pub last_at_ms: Option<i64>,
    pub last_occurrence: Option<String>,
    /// A one-time schedule that already ran never runs again unless its time changes.
    pub consumed: bool,
    pub next_run_ms: Option<i64>,
    pub once_ms: Option<i64>,
    pub description: Option<String>,
    pub conversation: Option<Conversation>,
    /// From a project's vendetta.toml: read-only but for pause and run now.
    pub file: Option<Source>,
    /// The project record it runs in, on `place`, when it names one
    /// instead of a folder.
    pub project_id: Option<String>,
    pub place: Option<String>,
}

/// The conversation a reusing schedule's runs go to, once a run started one.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub provider: String,
    pub session_id: String,
    pub conversation_key: String,
    pub session_file: Option<String>,
    pub since_ms: i64,
}

/// Where a file schedule is declared.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Source {
    pub folder: String,
    pub id: String,
    pub agent: Option<String>,
}

fn source(value: &Value) -> Option<Source> {
    if value["kind"] != "file" {
        return None;
    }
    Some(Source {
        folder: s(&value["folder"])?,
        id: s(&value["id"])?,
        agent: s(&value["agent"]),
    })
}

fn ms(value: &Value) -> Option<i64> {
    value.as_f64().map(|n| n as i64)
}

/// One record of `schedules` `list`; a hub schedule or one without an ID is none.
pub fn schedule(record: &Value) -> Option<Schedule> {
    let schedule = &record["schedule"];
    let id = s(&schedule["id"])?;
    if !schedule["hub"].is_null() {
        return None;
    }
    let (cron, at) = (s(&schedule["cron"]), s(&schedule["at"]));
    let session_id = s(&schedule["session_id"]);
    let target = if schedule["reuse"] == true {
        "reuse"
    } else if schedule["new"].as_bool().unwrap_or(session_id.is_none()) {
        "new"
    } else {
        "session"
    };
    let outcome = &record["last_outcome"];
    let last_status = s(&outcome["status"]);
    let conversation = &record["conversation"];
    let file = source(&schedule["source"]).or_else(|| source(&record["source"]));
    Some(Schedule {
        title: file.as_ref().map_or(id.clone(), |file| file.id.clone()),
        on_demand: cron.is_none() && at.is_none(),
        consumed: at.is_some() && s(&record["last_claimed_at"]) == at,
        once_ms: at.as_deref().and_then(clock::parse),
        timezone: s(&schedule["timezone"]),
        provider: s(&schedule["provider"]),
        target,
        session_file: s(&schedule["session_file"]),
        cwd: s(&schedule["cwd"]).unwrap_or_default(),
        tmux_session: s(&schedule["tmux_session"]).unwrap_or_default(),
        prompt: s(&schedule["prompt"]).unwrap_or_default(),
        enabled: schedule["enabled"].as_bool().unwrap_or(false),
        recovery_needed: record["recovery_needed"].as_bool().unwrap_or(false),
        last_at_ms: last_status
            .as_ref()
            .map(|_| ms(&outcome["at_ms"]).unwrap_or(0)),
        last_occurrence: last_status
            .as_ref()
            .map(|_| s(&outcome["occurrence"]).unwrap_or_default()),
        last_status,
        next_run_ms: record["next_run"].as_str().and_then(clock::parse),
        description: s(&record["description"]),
        conversation: (|| {
            Some(Conversation {
                provider: s(&conversation["provider"])?,
                session_id: s(&conversation["session_id"])?,
                conversation_key: s(&conversation["conversation_key"])?,
                session_file: s(&conversation["session_file"]),
                since_ms: ms(&conversation["since_ms"]).unwrap_or(0),
            })
        })(),
        file,
        project_id: s(&schedule["project_id"]),
        place: s(&schedule["place"]),
        id,
        cron,
        at,
        session_id,
    })
}

/// `schedules` `list`: whether the scheduler runs, and its schedules by title, ignoring case.
pub fn status(value: &Value) -> (bool, Vec<Schedule>) {
    let mut list: Vec<Schedule> = value["schedules"]
        .as_array()
        .map(|records| records.iter().filter_map(schedule).collect())
        .unwrap_or_default();
    list.sort_by_cached_key(|schedule| schedule.title.to_lowercase());
    (value["running"].as_bool().unwrap_or(false), list)
}

/// One past occurrence of a schedule.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub schedule: String,
    pub occurrence: String,
    pub status: String,
    pub label: String,
    pub troubled: bool,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub error: Option<String>,
    pub tmux_session: Option<String>,
    /// Run by hand: not at its time, nor by a trigger.
    pub manual: bool,
    /// What triggered it, from its `SOURCE:NAME:RUN` occurrence: the source
    /// and name, such as `webhook deploy`.
    pub trigger: Option<String>,
    pub topic: Option<String>,
    /// The agent a reusing schedule's run found gone: its session, why
    /// (`deleted` or `missing`), and that in words.
    pub replaced: Option<String>,
    pub replaced_cause: Option<String>,
    pub replaced_reason: Option<String>,
}

fn run(json: &Value) -> Option<Run> {
    let schedule = s(&json["id"])?;
    let status = s(&json["status"])?;
    let started_ms = ms(&json["started_ms"])?;
    let occurrence = s(&json["occurrence"]).unwrap_or_default();
    let parts: Vec<&str> = occurrence.splitn(3, ':').collect();
    let trigger = (parts.len() == 3 && !["at", "minute", "manual"].contains(&parts[0]))
        .then(|| format!("{} {}", parts[0], parts[1]));
    let manual =
        trigger.is_none() && !occurrence.starts_with("minute:") && !occurrence.starts_with("at:");
    let replaced = &json["receipt"]["replaced"];
    let replaced_id = s(&replaced["session_id"]);
    let reason = replaced_id
        .as_ref()
        .map(|_| s(&replaced["reason"]).unwrap_or_else(|| "missing".to_owned()));
    Some(Run {
        label: run_label(&status),
        troubled: run_troubled(&status),
        finished_ms: ms(&json["finished_ms"]),
        error: s(&json["error"]),
        tmux_session: s(&json["receipt"]["tmux_session"]),
        topic: s(&json["topic"]),
        replaced_cause: reason.clone(),
        replaced_reason: reason.map(|reason| {
            if reason == "deleted" {
                "it was deleted from the history"
            } else {
                "its provider no longer has it"
            }
            .to_owned()
        }),
        replaced: replaced_id,
        schedule,
        occurrence,
        status,
        started_ms,
        manual,
        trigger,
    })
}

/// A schedule's runs, newest first.
pub fn runs(value: &Value) -> Vec<Run> {
    let list = value["history"].as_array().or(value.as_array());
    let mut runs: Vec<Run> = list.into_iter().flatten().filter_map(run).collect();
    runs.reverse();
    runs
}
