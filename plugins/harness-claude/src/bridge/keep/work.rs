//! What goes on around a headless Claude's turns: background work, servers, sub-agents, wake-ups,
//! context use, cost, model and effort, rate limits, and login failures.

use super::super::side::Told;
use super::super::wire::HeaderEffort;
use super::turns::plain;
use super::{Desk, Talk, answer};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use vendetta_harness::native::{self, RateLimit, Subagent, SubagentStatus, Usage};
use vendetta_harness::status::{Background, BackgroundKind, MAX_BACKGROUND};
use vendetta_harness::usage::{ContextUse, model_name};
use vendetta_harness::wire::ToolCall;
use vendetta_harness_claude::Switch;
use vendetta_keeper::wire::Hit;

const MAX_LIMITS: usize = 8;
const MAX_SHOWN_TOOLS: usize = 4;
/// Delays before continuing a turn cut off by a transient API error (5 s, 30 s, 2 m),
/// matching `integrations/hooks/continuation.js`.
const CONTINUATION_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(120),
];
const USAGE_WINDOWS: [&str; 4] = [
    "five_hour",
    "seven_day",
    "seven_day_opus",
    "seven_day_sonnet",
];

#[derive(Default)]
pub(super) struct Work {
    /// Background tasks reported by the last `background_tasks_changed` (excluding `ambient: true`).
    tasks: Vec<Background>,
    /// `initialize` reported background tasks before any `background_tasks_changed` arrived.
    rejoined_tasks: bool,
    /// Active sub-agents, keyed by `task_id` / `agent_id`.
    agents: BTreeMap<String, AgentWork>,
    /// Open sub-agent permission requests: `plain(request_id) -> agent_id`.
    waiting_approvals: BTreeMap<String, String>,
    /// Scheduled session wake-ups (`session_crons.len()` from `Stop` hook or `initialize`).
    wakeups: u64,
    /// Asks how many are left, after a turn whose end no `Stop` hook told.
    wakeups_req: Option<String>,
    /// In-flight control requests to Claude (never stacked, never on a timer).
    context_req: Option<String>,
    usage_req: Option<String>,
    settings_req: Option<String>,
    /// Last model and effort reported by Claude or a switch:
    /// `effort` is `None` when unknown, `Some(None)` for the model's default, `Some(Some(level))`
    /// when set.
    model: Option<String>,
    effort: Option<Option<String>>,
    /// Whether Claude is currently compacting.
    compacting: bool,
    /// Last turn's running state, to detect a new turn starting.
    was_running: bool,
    /// Usage limit the last turn ended on, until the next turn starts.
    limit: Option<Hit>,
    /// Rate-limit kind and ISO reset time for `noted()` (never free text).
    limit_note: Option<(String, Option<String>)>,
    /// Login failure the last turn ended on, until the next turn starts.
    auth_failed: bool,
    /// Unrecovered error the last turn ended on, until the next turn starts.
    turn_error: bool,
    /// Current turn saw a transient Anthropic server error (`server_error` / `overloaded`).
    transient_error: bool,
    /// Current turn saw a failed API request (`isApiErrorMessage` / non-empty `error` on root assistant).
    api_error: bool,
    /// Consecutive automatic continuations attempted for transient API errors.
    continuations: usize,
    /// When the next automatic continuation should be sent.
    continue_at: Option<Instant>,
}

struct AgentWork {
    id: String,
    description: String,
    kind: Option<String>,
    name: Option<String>,
    model: Option<String>,
    started_ms: Option<i64>,
    activity: Option<String>,
    background: bool,
    open_calls: Vec<(String, ToolCall)>,
    last_call: Option<ToolCall>,
}

fn forget_context(desk: &mut Desk) {
    if let Some(usage) = desk.snapshot().usage.as_mut() {
        usage.context = None;
    }
}

impl Work {
    /// Non-sensitive state for the next keeper ([`super`]): never prompts, answers, tool
    /// arguments, task texts, or replies.
    pub(super) fn noted(&self) -> Value {
        let limit = self
            .limit_note
            .as_ref()
            .map(|(kind, resets_at)| json!({"kind": kind, "resets_at": resets_at}));
        let tasks: Value = self
            .tasks
            .iter()
            .map(|task| json!({"id": task.id, "kind": task.kind, "serving": task.serving}))
            .collect();
        json!({
            "tasks": tasks,
            "wakeups": self.wakeups,
            "auth_failed": self.auth_failed,
            "turn_error": self.turn_error,
            "limit": limit,
        })
    }

    pub(super) fn restore(&mut self, desk: &mut Desk, noted: &Value) {
        self.wakeups = noted["wakeups"].as_u64().unwrap_or(0);
        for entry in noted["tasks"].as_array().into_iter().flatten() {
            if self.tasks.len() >= MAX_BACKGROUND {
                break;
            }
            let Some(id) = entry["id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            let Ok(kind) = serde_json::from_value::<BackgroundKind>(entry["kind"].clone()) else {
                continue;
            };
            let item = Background {
                id: id.chars().take(128).collect(),
                kind,
                serving: kind == BackgroundKind::Shell && entry["serving"] == true,
                commands: Vec::new(),
            };
            if item.valid() {
                self.tasks.push(item);
            }
        }
        if !self.tasks.is_empty() {
            desk.snapshot().background = self.tasks.clone();
        }
        if noted["auth_failed"] == true {
            self.set_auth_failed(desk);
        }
        if noted["turn_error"] == true {
            self.set_turn_error(desk);
        }
        if let Some(kind) = valid_limit_kind(noted["limit"]["kind"].as_str()) {
            let resets_ms = noted["limit"]["resets_at"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| (dt.to_rfc3339(), dt.timestamp_millis()));
            let resets_at = resets_ms.as_ref().map(|(s, _)| s.clone());
            self.set_limit_hit(
                desk,
                limit_message(kind),
                Some(kind.to_owned()),
                resets_at.clone(),
            );
            if let Some((resets_at, ts_ms)) = resets_ms {
                if let Some(hit) = self.limit.clone() {
                    desk.host.limit_resets = Some((hit, Some(ts_ms)));
                }
                upsert_limit(
                    desk,
                    RateLimit {
                        kind: kind.to_owned(),
                        used_percent: 100.0,
                        resets_at: Some(resets_at),
                        at_ms: None,
                    },
                    false,
                );
            }
        }
    }

    /// Called once when a new keeper's first `initialize` succeeds.
    pub(super) fn opened(&mut self, desk: &mut Desk, _response: &Value) {
        self.ask_settings(desk);
        self.ask_usage(desk);
        self.ask_context(desk);
    }

    /// Called when an adopting keeper's `initialize` succeeds.
    pub(super) fn rejoined(&mut self, desk: &mut Desk, claude: &Value) {
        self.was_running = desk.running;
        if desk.running {
            self.clear_turn_errors(desk);
        }
        let work = &claude["work_in_flight"];
        match work["background_tasks"].as_u64() {
            Some(0) => {
                self.tasks.clear();
                desk.snapshot().background.clear();
                self.rejoined_tasks = false;
            }
            Some(n) if n as usize == self.tasks.len() => {
                self.rejoined_tasks = false;
            }
            Some(_) => {
                self.rejoined_tasks = true;
            }
            None => {
                self.rejoined_tasks = false;
            }
        }
        self.count_wakeups(claude);
        self.ask_settings(desk);
        self.ask_usage(desk);
        self.ask_context(desk);
    }

    fn count_wakeups(&mut self, claude: &Value) {
        if let Some(crons) = claude["work_in_flight"]["session_crons"].as_u64() {
            self.wakeups = crons;
        }
    }

    /// Updates what the snapshot derives from the current state (`subagents`, `shown`).
    pub(super) fn settle(&mut self, desk: &mut Desk) {
        let open_ids: Vec<String> = desk
            .snapshot()
            .approvals
            .iter()
            .map(|open| open.id.clone())
            .collect();
        self.waiting_approvals
            .retain(|request_id, _| open_ids.contains(request_id));

        let mut agents: Vec<&AgentWork> = self.agents.values().collect();
        agents.sort_by(|a, b| {
            a.started_ms
                .unwrap_or(0)
                .cmp(&b.started_ms.unwrap_or(0))
                .then_with(|| a.id.cmp(&b.id))
        });

        let subagents: Vec<Subagent> = agents
            .iter()
            .rev()
            .take(native::MAX_SUBAGENTS)
            .rev()
            .filter_map(|agent| {
                let waiting = self.waiting_approvals.values().any(|id| id == &agent.id);
                let tools: Vec<ToolCall> = if !agent.open_calls.is_empty() {
                    agent
                        .open_calls
                        .iter()
                        .map(|(_, call)| call.clone())
                        .collect()
                } else {
                    agent.last_call.iter().cloned().collect()
                };
                let shown = Subagent {
                    id: agent.id.clone(),
                    description: agent.description.clone(),
                    status: if waiting {
                        SubagentStatus::Waiting
                    } else {
                        SubagentStatus::Running
                    },
                    kind: agent.kind.clone(),
                    name: agent.name.clone(),
                    model: agent.model.clone(),
                    started_ms: agent.started_ms,
                    activity: agent.activity.clone(),
                    tools,
                };
                shown.valid().then_some(shown)
            })
            .collect();

        let shown_tools: Vec<ToolCall> = if desk.running || !self.agents.is_empty() {
            let open: Vec<ToolCall> = agents
                .iter()
                .flat_map(|agent| agent.open_calls.iter().map(|(_, call)| call.clone()))
                .collect();
            if !open.is_empty() {
                open.into_iter().rev().take(MAX_SHOWN_TOOLS).rev().collect()
            } else {
                agents
                    .iter()
                    .rev()
                    .find_map(|agent| agent.last_call.clone())
                    .into_iter()
                    .collect()
            }
        } else {
            Vec::new()
        };

        for task in &mut self.tasks {
            if task.kind == BackgroundKind::Shell
                && let Some(judge) = desk.host.serving.get(&task.id)
            {
                task.serving = judge.serving();
            }
        }

        let snapshot = desk.snapshot();
        snapshot.subagents = subagents;
        snapshot.shown = shown_tools;
    }

    /// Whether something runs on, a server alone left out, or wakes it.
    pub(super) fn goes_on(&self, desk: &Desk) -> bool {
        let serves = |task: &Background| {
            task.kind == BackgroundKind::Shell
                && match desk.host.serving.get(&task.id) {
                    Some(judge) => judge.serving(),
                    None => task.serving,
                }
        };
        self.rejoined_tasks
            || self.wakeups > 0
            || self.continue_at.is_some()
            || self.tasks.iter().any(|task| !serves(task))
    }

    pub(super) fn rests(&self) -> bool {
        self.continue_at.is_none()
    }

    pub(super) fn continue_due(&self) -> Option<Instant> {
        self.continue_at
    }

    pub(super) fn reset_continuation(&mut self) {
        self.transient_error = false;
        self.continuations = 0;
        self.continue_at = None;
    }

    fn schedule_continuation(&mut self, desk: &mut Desk, now: Instant) {
        if let Some(&delay) = CONTINUATION_DELAYS.get(self.continuations) {
            self.continuations += 1;
            self.continue_at = Some(now + delay);
        } else {
            self.continuations = 0;
            self.continue_at = None;
            self.set_turn_error(desk);
        }
    }

    pub(super) fn tick(&mut self, desk: &mut Desk, now: Instant, ready: bool) -> bool {
        if !self.continue_at.is_some_and(|at| now >= at) {
            return false;
        }
        self.continue_at = None;
        if ready && !self.auth_failed && self.limit.is_none() {
            desk.out.push(json!({
                "type": "user",
                "message": {"role": "user", "content": vendetta_harness_claude::CONTINUE},
            }));
        } else {
            self.continuations = 0;
        }
        true
    }

    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) {
        self.handle_responses(desk, line);

        match line["type"].as_str().unwrap_or_default() {
            "system" => self.heard_system(desk, line),
            "assistant" => self.heard_assistant(desk, line),
            "user" => self.heard_user(line),
            "result" => self.heard_result(desk, line),
            "rate_limit_event" => self.heard_rate_limit(desk, line),
            "control_request" => self.heard_control_request(line),
            "control_cancel_request" => {
                if let Some(id) = line["request_id"].as_str() {
                    self.waiting_approvals.remove(&plain(id));
                }
            }
            _ => {}
        }
    }

    /// The context is unknown from a compaction's start until Claude, asked after it, says it.
    fn compacts(&mut self, desk: &mut Desk, now: bool) {
        let was = std::mem::replace(&mut self.compacting, now);
        if now {
            forget_context(desk);
            self.context_req = None;
        } else if was {
            self.ask_context(desk);
        }
    }

    fn ask_context(&mut self, desk: &mut Desk) {
        if self.compacting {
            return;
        }
        self.context_req = desk
            .ask(json!({"subtype": "get_context_usage", "detail": "summary"}))
            .ok();
    }

    fn ask_usage(&mut self, desk: &mut Desk) {
        self.usage_req = desk
            .ask(json!({"subtype": "get_usage", "skip_behaviors": true}))
            .ok();
    }

    /// A `/model` or `/effort` command answered with `switch`: show it at once and ask
    /// `get_settings` so the applied model and effort are known without waiting for a turn.
    pub(super) fn switched(&mut self, desk: &mut Desk, switch: Switch) {
        match switch {
            Switch::Model(name) => {
                self.model = Some(model_name(&name));
                self.effort = None;
            }
            Switch::Effort(level) => {
                self.effort = Some(level);
            }
        }
        self.set_header(desk);
        self.ask_settings(desk);
    }

    fn ask_settings(&mut self, desk: &mut Desk) {
        self.settings_req = desk.ask(json!({"subtype": "get_settings"})).ok();
    }

    fn handle_responses(&mut self, desk: &mut Desk, line: &Value) {
        if let Some(answered) = answer(line, self.context_req.as_deref()) {
            self.context_req = None;
            if let Ok(resp) = answered
                && let Some(used) = resp["totalTokens"].as_u64()
            {
                let window = resp["maxTokens"]
                    .as_u64()
                    .filter(|w| *w > 0)
                    .or_else(|| resp["rawMaxTokens"].as_u64().filter(|w| *w > 0));
                desk.snapshot()
                    .usage
                    .get_or_insert_with(Usage::default)
                    .context = Some(ContextUse { used, window });
            }
        }
        if let Some(answered) = answer(line, self.wakeups_req.as_deref()) {
            self.wakeups_req = None;
            if let Ok(claude) = answered {
                self.count_wakeups(claude);
            }
        }
        if let Some(answered) = answer(line, self.usage_req.as_deref()) {
            self.usage_req = None;
            if let Ok(resp) = answered {
                if let Some(cost) = resp["session"]["total_cost_usd"]
                    .as_f64()
                    .filter(|cost| cost.is_finite() && *cost >= 0.0)
                {
                    desk.snapshot()
                        .usage
                        .get_or_insert_with(Usage::default)
                        .cost_usd = Some(cost);
                }
                for limit in parse_usage_limits(&resp["rate_limits"]) {
                    upsert_limit(desk, limit, false);
                }
            }
        }
        if let Some(answered) = answer(line, self.settings_req.as_deref()) {
            self.settings_req = None;
            if let Ok(resp) = answered {
                if let Some(model) = resp["applied"]["model"].as_str().filter(|m| !m.is_empty()) {
                    self.model = Some(model_name(model));
                }
                if resp["applied"].is_object() {
                    self.effort = Some(resp["applied"]["effort"].as_str().map(str::to_owned));
                    self.set_header(desk);
                }
            }
        }
    }

    fn set_header(&mut self, desk: &mut Desk) {
        let Some(model) = self.model.clone() else {
            return;
        };
        if let Some(header) = HeaderEffort::named(model, self.effort.clone()) {
            desk.host.own.effort = Some(header);
            desk.host.note_header();
        }
    }

    fn heard_system(&mut self, desk: &mut Desk, line: &Value) {
        match line["subtype"].as_str().unwrap_or_default() {
            "session_state_changed" => {
                let running = line["state"] != "idle";
                if running && !self.was_running {
                    self.clear_turn_errors(desk);
                    self.continue_at = None;
                    self.transient_error = false;
                    self.api_error = false;
                } else if !running {
                    self.compacts(desk, false);
                    self.agents.retain(|_, agent| agent.background);
                }
                self.was_running = running;
            }
            "init" => {
                if let Some(raw_model) = line["model"].as_str().filter(|m| !m.is_empty()) {
                    let display = model_name(raw_model);
                    if self.model.as_deref() != Some(display.as_str()) {
                        let had = self.model.is_some();
                        self.model = Some(display);
                        if had {
                            self.effort = None;
                        }
                        self.set_header(desk);
                        if had {
                            self.ask_settings(desk);
                        }
                    }
                }
            }
            "status" => {
                self.compacts(desk, line["status"] == "compacting");
            }
            "compact_boundary" => {
                forget_context(desk);
                self.ask_context(desk);
            }
            "background_tasks_changed" => self.heard_background_tasks(desk, line),
            "task_started" => {
                if line["ambient"] != true
                    && line["task_type"] == "local_agent"
                    && let Some(id) = line["task_id"].as_str().filter(|id| !id.is_empty())
                {
                    self.upsert_agent(id, line, line["is_backgrounded"] == true);
                }
            }
            "task_progress" => {
                if let Some(id) = line["task_id"].as_str()
                    && let Some(agent) = self.agents.get_mut(id)
                {
                    if let Some(activity) = clip(line["description"].as_str(), 300)
                        && activity != agent.description
                    {
                        agent.activity = Some(activity);
                    }
                    if agent.kind.is_none() {
                        agent.kind = clip(line["subagent_type"].as_str(), 64);
                    }
                }
            }
            "task_updated" => {
                if let Some(id) = line["task_id"].as_str()
                    && matches!(
                        line["patch"]["status"].as_str(),
                        Some("completed" | "failed" | "killed")
                    )
                {
                    self.agents.remove(id);
                }
            }
            "task_notification" => {
                if let Some(id) = line["task_id"].as_str() {
                    self.agents.remove(id);
                }
            }
            "api_retry" => self.heard_api_retry(desk, line),
            _ => {}
        }
    }

    fn heard_api_retry(&mut self, desk: &mut Desk, line: &Value) {
        if line["error"] == "authentication_failed" || line["error_status"] == 401 {
            self.set_auth_failed(desk);
        }
        if let Some(ul) = line["usage_limit"].as_object() {
            let kind = valid_limit_kind(ul.get("rate_limit_type").and_then(Value::as_str));
            let resets_at = ul
                .get("resets_at")
                .and_then(Value::as_i64)
                .and_then(unix_secs_rfc3339);
            if let Some(kind) = kind {
                upsert_limit(
                    desk,
                    RateLimit {
                        kind: kind.to_owned(),
                        used_percent: 100.0,
                        resets_at: resets_at.clone(),
                        at_ms: None,
                    },
                    true,
                );
            }
            let message = kind
                .map(limit_message)
                .unwrap_or_else(|| "Rate limit reached".into());
            self.set_limit_hit(desk, message, kind.map(str::to_owned), resets_at);
        }
    }

    fn heard_background_tasks(&mut self, desk: &mut Desk, line: &Value) {
        let Some(tasks) = line["tasks"].as_array() else {
            return;
        };
        self.rejoined_tasks = false;
        let mut background = Vec::new();
        let mut live_agents = Vec::new();
        for task in tasks.iter().filter(|task| task["ambient"] != true) {
            let Some(id) = task["task_id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            let kind = background_kind(task["task_type"].as_str().unwrap_or_default());
            let item = Background {
                id: id.chars().take(128).collect(),
                kind,
                serving: false,
                commands: Vec::new(),
            };
            if item.valid() && background.len() < MAX_BACKGROUND {
                background.push(item);
            }
            if kind == BackgroundKind::Subagent {
                live_agents.push(id.to_owned());
                self.upsert_agent(id, task, true);
            }
        }
        self.agents
            .retain(|id, agent| !agent.background || live_agents.iter().any(|live| live == id));
        self.tasks = background.clone();
        desk.snapshot().background = background;
    }

    fn upsert_agent(&mut self, id: &str, value: &Value, background: bool) {
        let name = clip(value["name"].as_str(), 64);
        let description = clip(value["description"].as_str(), 300)
            .or_else(|| name.clone())
            .unwrap_or_else(|| "Subagent".into());
        let kind = clip(value["subagent_type"].as_str(), 64);
        let model = value["model"]
            .as_str()
            .filter(|m| !m.is_empty() && *m != "<synthetic>")
            .map(model_name)
            .and_then(|m| clip(Some(&m), 64));
        let started_ms = value["start_time"].as_i64().filter(|&ms| ms > 0);
        match self.agents.get_mut(id) {
            Some(agent) => {
                agent.background |= background;
                if clip(value["description"].as_str(), 300).is_some() {
                    agent.description = description;
                }
                if kind.is_some() {
                    agent.kind = kind;
                }
                if name.is_some() {
                    agent.name = name;
                }
                if model.is_some() {
                    agent.model = model;
                }
                if agent.started_ms.is_none() {
                    agent.started_ms = started_ms;
                }
            }
            None => {
                self.agents.insert(
                    id.to_owned(),
                    AgentWork {
                        id: id.chars().take(128).collect(),
                        description,
                        kind,
                        name,
                        model,
                        started_ms,
                        activity: None,
                        background,
                        open_calls: Vec::new(),
                        last_call: None,
                    },
                );
            }
        }
    }

    fn heard_assistant(&mut self, desk: &mut Desk, line: &Value) {
        if is_root(line) {
            match line["error"].as_str() {
                Some("authentication_failed") => self.set_auth_failed(desk),
                Some("rate_limit") => {
                    self.set_limit_hit(desk, "Rate limit reached".into(), None, None);
                }
                Some("server_error" | "overloaded") => self.transient_error = true,
                Some(other) if !other.is_empty() => self.api_error = true,
                _ if line["isApiErrorMessage"] == true => self.api_error = true,
                _ => {}
            }
            return;
        }
        if let Some(agent_id) = line["agent_id"].as_str()
            && let Some(agent) = self.agents.get_mut(agent_id)
        {
            if agent.model.is_none()
                && let Some(raw) = line["message"]["model"]
                    .as_str()
                    .filter(|m| !m.is_empty() && *m != "<synthetic>")
            {
                agent.model = clip(Some(&model_name(raw)), 64);
            }
            let blocks = line["message"]["content"].as_array().into_iter().flatten();
            for block in blocks.filter(|b| b["type"] == "tool_use") {
                let (Some(call_id), Some(tool_name)) = (
                    block["id"].as_str(),
                    block["name"].as_str().filter(|n| !n.is_empty()),
                ) else {
                    continue;
                };
                let (shown_name, detail) = vendetta_harness::tool_call(tool_name, &block["input"]);
                agent.open_calls.retain(|(id, _)| id != call_id);
                agent.open_calls.push((
                    call_id.to_owned(),
                    ToolCall {
                        name: shown_name,
                        detail,
                        done: false,
                    },
                ));
                if agent.open_calls.len() > MAX_SHOWN_TOOLS {
                    agent.open_calls.remove(0);
                }
            }
        }
    }

    fn heard_user(&mut self, line: &Value) {
        if is_root(line) {
            let result = &line["tool_use_result"];
            if let Some(agent_id) = result["agentId"].as_str() {
                if result["isAsync"] != true {
                    self.agents.remove(agent_id);
                } else if let Some(resolved) = result["resolvedModel"]
                    .as_str()
                    .filter(|m| !m.is_empty() && *m != "<synthetic>")
                    && let Some(agent) = self.agents.get_mut(agent_id)
                {
                    agent.model = clip(Some(&model_name(resolved)), 64);
                }
            }
        } else if let Some(agent_id) = line["agent_id"].as_str()
            && let Some(agent) = self.agents.get_mut(agent_id)
        {
            let blocks = line["message"]["content"].as_array().into_iter().flatten();
            for block in blocks.filter(|b| b["type"] == "tool_result") {
                if let Some(call_id) = block["tool_use_id"].as_str()
                    && let Some(pos) = agent.open_calls.iter().position(|(id, _)| id == call_id)
                {
                    let (_, mut call) = agent.open_calls.remove(pos);
                    call.done = true;
                    agent.last_call = Some(call);
                }
            }
        }
    }

    fn heard_result(&mut self, desk: &mut Desk, line: &Value) {
        if let Some(cost) = line["total_cost_usd"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
        {
            desk.snapshot()
                .usage
                .get_or_insert_with(Usage::default)
                .cost_usd = Some(cost);
        }

        let transient = std::mem::take(&mut self.transient_error);
        let failed_request = std::mem::take(&mut self.api_error);
        if line["is_error"] == true {
            // The wake-up that began it may have been the last. Only the first request's answer
            // counts them, and Claude takes that one again as from the next keeper.
            if self.wakeups > 0 {
                self.wakeups_req = desk.ask(super::hooks::initialize(None)).ok();
            }
            let status = line["api_error_status"].as_u64();
            let text = line["result"].as_str().unwrap_or_default();
            if status == Some(401) || is_auth_failure_text(text) {
                self.set_auth_failed(desk);
                self.reset_continuation();
            } else if status == Some(429) {
                let message = clip(Some(text), 200).unwrap_or_else(|| "Rate limit reached".into());
                self.set_limit_hit(desk, message, None, None);
                self.reset_continuation();
            } else if self.auth_failed || self.limit.is_some() {
                self.reset_continuation();
            } else if transient || status.is_some_and(|s| (500..600).contains(&s)) {
                self.schedule_continuation(desk, Instant::now());
            } else {
                self.reset_continuation();
                // Only a failed API request sets turn_error; a stopped turn
                // (`error_during_execution`), terminal-only command, or compaction does not.
                if failed_request || status.is_some() {
                    self.set_turn_error(desk);
                }
            }
        } else {
            // It was refused in between, and went through.
            self.clear_turn_errors(desk);
            self.reset_continuation();
        }

        self.ask_context(desk);
        self.ask_usage(desk);
    }

    fn heard_rate_limit(&mut self, desk: &mut Desk, line: &Value) {
        let info = &line["rate_limit_info"];
        if !info.is_object() {
            return;
        }
        let rejected = info["status"].as_str() == Some("rejected");
        let parsed = parse_rate_limit_event(info, rejected);
        let (kind, resets_at) = match parsed {
            Some(limit) => {
                let note = (limit.kind.clone(), limit.resets_at.clone());
                upsert_limit(desk, limit, true);
                (Some(note.0), note.1)
            }
            None => (None, None),
        };
        if rejected {
            let message = kind
                .as_deref()
                .map(limit_message)
                .unwrap_or_else(|| "Rate limit reached".into());
            self.set_limit_hit(desk, message, kind, resets_at);
        }
    }

    fn heard_control_request(&mut self, line: &Value) {
        let request = &line["request"];
        match request["subtype"].as_str().unwrap_or_default() {
            "can_use_tool" => {
                if let (Some(request_id), Some(agent_id)) = (
                    line["request_id"].as_str(),
                    request["agent_id"].as_str().filter(|id| !id.is_empty()),
                ) {
                    self.waiting_approvals
                        .insert(plain(request_id), agent_id.to_owned());
                }
            }
            "hook_callback" => {
                let input = &request["input"];
                if input["hook_event_name"] == "Stop"
                    && input["agent_id"].is_null()
                    && let Some(crons) = input["session_crons"].as_array()
                {
                    self.wakeups = crons.len() as u64;
                }
            }
            _ => {}
        }
    }

    fn set_auth_failed(&mut self, desk: &mut Desk) {
        self.auth_failed = true;
        desk.snapshot().auth_failed = true;
    }

    fn set_limit_hit(
        &mut self,
        desk: &mut Desk,
        message: String,
        kind: Option<String>,
        resets_at: Option<String>,
    ) {
        if kind.is_none() && self.limit_note.is_some() {
            return;
        }
        let hit = Hit { message };
        if hit.valid() {
            self.limit = Some(hit.clone());
            desk.snapshot().limit = Some(hit);
            if let Some(kind) = kind {
                self.limit_note = Some((kind, resets_at));
            }
        }
    }

    fn set_turn_error(&mut self, desk: &mut Desk) {
        self.turn_error = true;
        desk.snapshot().turn_error = Some(String::new());
    }

    fn clear_turn_errors(&mut self, desk: &mut Desk) {
        self.limit = None;
        self.limit_note = None;
        self.auth_failed = false;
        self.turn_error = false;
        let snapshot = desk.snapshot();
        snapshot.limit = None;
        snapshot.auth_failed = false;
        snapshot.turn_error = None;
    }
}

fn valid_limit_kind(kind: Option<&str>) -> Option<&str> {
    kind.filter(|k| !k.is_empty() && k.len() <= 64 && !k.chars().any(char::is_control))
}

fn is_root(line: &Value) -> bool {
    line["parent_tool_use_id"].is_null() && line["agent_id"].is_null()
}

fn background_kind(task_type: &str) -> BackgroundKind {
    match task_type {
        "local_bash" => BackgroundKind::Shell,
        "local_agent" => BackgroundKind::Subagent,
        "monitor" => BackgroundKind::Monitor,
        _ => BackgroundKind::Task,
    }
}

fn clip(value: Option<&str>, max: usize) -> Option<String> {
    let line = value?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let clean: String = line.chars().filter(|c| !c.is_control()).take(max).collect();
    (!clean.is_empty()).then_some(clean)
}

fn is_auth_failure_text(text: &str) -> bool {
    text.contains("Please run /login")
        || text.contains("Login expired")
        || text.contains("OAuth token revoked")
}

fn limit_message(kind: &str) -> String {
    match kind {
        "five_hour" => "You've hit your 5-hour limit".into(),
        "seven_day" => "You've hit your weekly limit".into(),
        "seven_day_opus" => "You've hit your Opus weekly limit".into(),
        "seven_day_sonnet" => "You've hit your Sonnet weekly limit".into(),
        _ => "Rate limit reached".into(),
    }
}

fn unix_secs_rfc3339(secs: i64) -> Option<String> {
    (secs > 0)
        .then(|| DateTime::from_timestamp(secs, 0).map(|dt| dt.to_rfc3339()))
        .flatten()
}

fn upsert_limit(desk: &mut Desk, mut incoming: RateLimit, fresh: bool) {
    let usage = desk.snapshot().usage.get_or_insert_with(Usage::default);
    let now = Utc::now().timestamp_millis();
    if let Some(existing) = usage.limits.iter_mut().find(|l| l.kind == incoming.kind) {
        if existing.used_percent == incoming.used_percent
            && existing.resets_at == incoming.resets_at
        {
            return;
        }
        incoming.at_ms = Some(now);
        *existing = incoming;
    } else if usage.limits.len() < MAX_LIMITS {
        if fresh {
            incoming.at_ms = Some(now);
        }
        usage.limits.push(incoming);
    }
}

/// Parses `SDKRateLimitInfo`: `utilization` is a fraction (0.87 = 87%, may exceed 1),
/// `resetsAt` is unix seconds.
fn parse_rate_limit_event(info: &Value, rejected: bool) -> Option<RateLimit> {
    let kind = valid_limit_kind(info["rateLimitType"].as_str())?;
    let used_percent = info["utilization"]
        .as_f64()
        .map(|u| u * 100.0)
        .or(rejected.then_some(100.0))?;
    if !used_percent.is_finite() || !(0.0..=1000.0).contains(&used_percent) {
        return None;
    }
    let resets_at = info["resetsAt"].as_i64().and_then(unix_secs_rfc3339);
    Some(RateLimit {
        kind: kind.to_owned(),
        used_percent,
        resets_at,
        at_ms: None,
    })
}

/// Parses `SDKControlGetUsageResponse.rate_limits`: only the four named windows, where
/// `utilization` is a percentage 0–100 and `resets_at` is an ISO 8601 string.
fn parse_usage_limits(value: &Value) -> Vec<RateLimit> {
    let mut out = Vec::new();
    for kind in USAGE_WINDOWS {
        let entry = &value[kind];
        let Some(used_percent) = entry["utilization"]
            .as_f64()
            .filter(|u| u.is_finite() && (0.0..=1000.0).contains(u))
        else {
            continue;
        };
        let resets_at = entry["resets_at"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .map(str::to_owned);
        out.push(RateLimit {
            kind: kind.to_owned(),
            used_percent,
            resets_at,
            at_ms: None,
        });
    }
    out
}
