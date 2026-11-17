//! Codex: session roots and headers, resume arguments, transcript records, and progress.

use super::info::{self, ContextUse, Credits, Info, Limit, Model, Records, Tokens};
use super::{
    ProgressBlocks, SessionLayout, TurnEvent, complete_line, header_identity, safe_session_id,
};
use crate::{
    agents::transcripts::{MAX_MESSAGE_ID_BYTES, Message},
    chooser::titles::Titles,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_protocol::Provider;

pub(super) fn session_roots(home: Option<&Path>) -> Vec<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".codex")))
        .into_iter()
        .flat_map(|root| [root.join("sessions"), root.join("archived_sessions")])
        .collect()
}

pub(super) fn session_layout(id: &str) -> SessionLayout {
    SessionLayout {
        suffix: format!("-{id}.jsonl"),
        exact_name: false,
        max_depth: 3,
        skip_directory: None,
    }
}

pub(super) fn session_header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    let header: serde_json::Value = serde_json::from_str(&complete_line(reader)?).ok()?;
    if header["type"] != "session_meta" {
        return None;
    }
    let metadata = &header["payload"];
    header_identity(
        metadata["id"].as_str()?,
        metadata["cwd"].as_str()?,
        id,
        safe_session_id,
    )
}

pub(super) fn resume_arguments(id: &str) -> Vec<&str> {
    vec!["resume", id]
}

/// Codex's default limit, the one with no model or feature of its own.
const DEFAULT_LIMIT: &str = "codex";
/// The most limit IDs kept.
const LIMIT_IDS: usize = 8;

/// The rate limits Codex last reported for one limit ID.
struct Bucket {
    id: String,
    scope: Option<String>,
    windows: Vec<Limit>,
}

/// What a Codex rollout says about the model, context, and usage.
#[derive(Default)]
pub(super) struct Usage {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    summary: Option<String>,
    mode: Option<String>,
    at: Option<i64>,
    context: Option<ContextUse>,
    /// Totals of earlier process lifetimes: Codex counts each one from zero.
    carried: Tokens,
    lifetime: Tokens,
    reported: Option<u64>,
    responses: u64,
    buckets: Vec<Bucket>,
    plan: Option<String>,
    credits: Option<Credits>,
}

impl Records for Usage {
    const MARKERS: &'static [&'static str] = &[
        "\"type\":\"session_meta\"",
        "\"type\":\"turn_context\"",
        "\"type\":\"token_count\"",
    ];

    fn observe(&mut self, record: &Value, session_id: &str) {
        let payload = &record["payload"];
        match record["type"].as_str() {
            Some("session_meta") if payload["id"].as_str() == Some(session_id) => {
                self.provider = info::label(&payload["model_provider"]);
            }
            Some("turn_context") => {
                if let Some(model) = info::label(&payload["model"]) {
                    self.model = Some(model);
                }
                self.effort = info::label(&payload["effort"]);
                self.summary = info::label(&payload["summary"]);
                self.mode = info::label(&payload["collaboration_mode"]["mode"]);
                self.at = info::timestamp_ms(record).or(self.at);
            }
            Some("event_msg") if payload["type"] == "token_count" => {
                let at = info::timestamp_ms(record);
                if payload["info"].is_object() {
                    self.token_count(&payload["info"]);
                    self.at = at.or(self.at);
                }
                if payload["rate_limits"].is_object() {
                    self.rate_limits(&payload["rate_limits"], at);
                }
            }
            _ => {}
        }
    }

    fn info(&self, complete: bool, _: &Path) -> Info {
        let model = self.model.as_deref().map(|id| {
            let mut model = Model::new(id);
            model.provider = self.provider.clone();
            model.effort = self.effort.clone();
            let mut detail = Vec::new();
            match self.summary.as_deref() {
                Some("none") => detail.push("no reasoning summaries".to_owned()),
                Some(summary) if summary != "auto" => {
                    detail.push(format!("{summary} reasoning summaries"));
                }
                _ => {}
            }
            if let Some(mode) = self.mode.as_deref().filter(|mode| *mode != "default") {
                detail.push(format!("{mode} mode"));
            }
            model.detail = (!detail.is_empty()).then(|| detail.join(", "));
            model
        });
        let mut totals = self.carried;
        totals.add(self.lifetime);
        let now = chrono::Utc::now().timestamp_millis();
        let mut buckets: Vec<&Bucket> = self.buckets.iter().collect();
        buckets.sort_by_key(|bucket| bucket.id != DEFAULT_LIMIT);
        let limits = buckets
            .into_iter()
            .flat_map(|bucket| {
                bucket.windows.iter().map(|window| Limit {
                    scope: bucket.scope.clone(),
                    ..window.clone()
                })
            })
            // Once a window resets, what it holds since is unknown.
            .filter(|limit| limit.resets_at_ms.is_none_or(|resets| resets > now))
            .collect();
        Info {
            as_of_ms: self.at,
            model,
            context: self.context,
            session: (complete && self.reported.is_some())
                .then(|| totals.session(self.responses, None)),
            limits,
            plan: self.plan.clone(),
            credits: self.credits.clone(),
            ..Info::default()
        }
    }
}

impl Usage {
    fn token_count(&mut self, counted: &Value) {
        let last = &counted["last_token_usage"];
        let total = &counted["total_token_usage"];
        if let Some(reported) = total["total_tokens"].as_u64() {
            match self.reported {
                Some(previous) if previous == reported => {}
                // A resumed process starts again from its first response.
                Some(previous)
                    if reported < previous || last["total_tokens"].as_u64() == Some(reported) =>
                {
                    self.carried.add(self.lifetime);
                    self.responses += 1;
                }
                _ => self.responses += 1,
            }
            self.lifetime = tokens(total);
            self.reported = Some(reported);
        }
        if last.is_object() {
            // Codex's own measure: reasoning leaves the context after its turn.
            let used = last["total_tokens"]
                .as_u64()
                .unwrap_or_else(|| {
                    info::count(&last["input_tokens"]) + info::count(&last["output_tokens"])
                })
                .saturating_sub(info::count(&last["reasoning_output_tokens"]));
            self.context = Some(ContextUse {
                used,
                window: counted["model_context_window"]
                    .as_u64()
                    .filter(|window| *window > 0),
            });
        }
    }

    fn rate_limits(&mut self, limits: &Value, at: Option<i64>) {
        if let Some(plan) = info::label(&limits["plan_type"]) {
            self.plan = Some(plan);
        }
        let credits = &limits["credits"];
        if credits.is_object() {
            let unlimited = credits["unlimited"] == true;
            self.credits = (unlimited || credits["has_credits"] == true).then(|| Credits {
                balance: info::label(&credits["balance"]).or_else(|| {
                    credits["balance"]
                        .as_f64()
                        .map(|balance| balance.to_string())
                }),
                unlimited,
            });
        }
        let id = info::label(&limits["limit_id"]).unwrap_or_else(|| DEFAULT_LIMIT.to_owned());
        let windows = ["primary", "secondary"]
            .into_iter()
            .filter_map(|key| {
                let window = &limits[key];
                let used = window["used_percent"]
                    .as_f64()
                    .filter(|used| used.is_finite())?;
                let minutes = window["window_minutes"]
                    .as_u64()
                    .filter(|minutes| *minutes > 0);
                Some(Limit {
                    name: minutes.map_or_else(|| key.to_owned(), info::window_name),
                    scope: None,
                    used_percent: used,
                    window_minutes: minutes,
                    resets_at_ms: window["resets_at"]
                        .as_i64()
                        .map(|seconds| seconds.saturating_mul(1000)),
                    as_of_ms: at,
                })
            })
            .collect();
        let bucket = Bucket {
            scope: info::label(&limits["limit_name"])
                .or_else(|| (id != DEFAULT_LIMIT).then(|| id.clone())),
            id,
            windows,
        };
        if let Some(existing) = self.buckets.iter_mut().find(|known| known.id == bucket.id) {
            *existing = bucket;
        } else if self.buckets.len() < LIMIT_IDS {
            self.buckets.push(bucket);
        }
    }
}

/// Codex counts cached and cache-written tokens within the input.
fn tokens(usage: &Value) -> Tokens {
    let cached = info::count(&usage["cached_input_tokens"]);
    let written = info::count(&usage["cache_write_input_tokens"]);
    Tokens {
        input: info::count(&usage["input_tokens"])
            .saturating_sub(cached)
            .saturating_sub(written),
        output: info::count(&usage["output_tokens"]),
        cache_read: cached,
        cache_write: written,
        reasoning: usage["reasoning_output_tokens"].as_u64(),
    }
}

/// The Codex thread name for this exact ID, from the session index beside `sessions/`.
pub(crate) fn conversation_title(
    path: &Path,
    id: &str,
    indexes: &mut HashMap<PathBuf, Option<Titles>>,
) -> Option<String> {
    let root = path
        .ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .is_some_and(|name| name == "sessions" || name == "archived_sessions")
        })?
        .parent()?;
    // This map belongs to one history refresh, never to a global or
    // persistent cache. Failed reads are shared within that refresh too.
    if !indexes.contains_key(root) {
        let mut titles = Titles::default();
        let loaded = titles
            .refresh(&root.join("session_index.jsonl"))
            .ok()
            .map(|()| titles);
        indexes.insert(root.to_owned(), loaded);
    }
    Some(indexes.get(root)?.as_ref()?.get(id)?.trim().to_owned())
}

pub(super) fn parse_final(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    if value["type"] != "response_item" {
        return None;
    }
    let payload = &value["payload"];
    if payload["type"] != "message"
        || payload["role"] != "assistant"
        || payload["phase"] != "final_answer"
    {
        return None;
    }
    let text = payload["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "output_text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let id = payload["id"]
        .as_str()
        .or_else(|| value["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| super::fallback_id(Provider::Codex, line_start, line_hash));
    Some(Message {
        id,
        text,
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    })
}

pub(super) fn reminder_content(value: &Value) -> Option<&Value> {
    if value["type"] == "response_item"
        && value["payload"]["type"] == "message"
        && value["payload"]["role"] == "user"
    {
        Some(&value["payload"]["content"])
    } else if value["type"] == "event_msg" && value["payload"]["type"] == "user_message" {
        Some(&value["payload"]["message"])
    } else {
        None
    }
}

pub(super) fn is_final(value: &Value) -> bool {
    value["payload"]["role"] == "assistant" && value["payload"]["phase"] == "final_answer"
}

pub(super) fn turn_event(value: &Value) -> TurnEvent {
    let payload = &value["payload"];
    if value["type"] == "turn_context"
        || (value["type"] == "event_msg"
            && matches!(
                payload["type"].as_str(),
                Some("task_started" | "turn_started")
            ))
    {
        payload["turn_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
            .map_or(TurnEvent::None, |id| TurnEvent::Opened(id.to_owned()))
    } else if (value["type"] == "event_msg"
        && matches!(
            payload["type"].as_str(),
            Some("task_complete" | "task_completed" | "turn_completed" | "turn_aborted")
        ))
        || (value["type"] == "response_item"
            && payload["type"] == "message"
            && payload["role"] == "assistant"
            && payload["phase"] == "final_answer")
    {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// A record that is itself a tool call: function, custom tool, or local shell.
pub(super) fn calls(value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    let call = &value["payload"];
    if value["type"] != "response_item" {
        return Vec::new();
    }
    let id = call["call_id"].as_str();
    match call["type"].as_str() {
        Some("function_call") => call["name"]
            .as_str()
            .map(|name| (id, name, &call["arguments"])),
        Some("custom_tool_call") => call["name"].as_str().map(|name| (id, name, &call["input"])),
        Some("local_shell_call") => Some((id, "shell", &call["action"]["command"])),
        _ => None,
    }
    .into_iter()
    .collect()
}

/// The tool call a tool-output record answers.
pub(super) fn answered(value: &Value) -> Vec<&str> {
    let output = &value["payload"];
    if value["type"] != "response_item"
        || !matches!(
            output["type"].as_str(),
            Some("function_call_output" | "custom_tool_call_output")
        )
    {
        return Vec::new();
    }
    output["call_id"].as_str().into_iter().collect()
}

/// Readable reasoning summaries and commentary messages; encrypted reasoning is never eligible.
pub(super) fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
    if value["type"] != "response_item" {
        return None;
    }
    let message = &value["payload"];
    if message["type"] == "reasoning" {
        Some(ProgressBlocks {
            blocks: message["summary"].as_array()?,
            text_type: "",
            thinking_type: "summary_text",
            thinking_field: "text",
            commentary: false,
        })
    } else if message["type"] == "message"
        && message["role"] == "assistant"
        && message["phase"] == "commentary"
    {
        Some(ProgressBlocks {
            blocks: message["content"].as_array()?,
            text_type: "output_text",
            thinking_type: "",
            thinking_field: "text",
            commentary: true,
        })
    } else {
        None
    }
}
