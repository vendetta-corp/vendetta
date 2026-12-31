//! What Claude Code's root records, and the files it keeps beside them, say
//! about a conversation's model, context, usage, and account limits.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    UsageRecords,
    usage::{self as info, ContextUse, Info, Limit, Tokens},
};

/// The beta that gave older models a million-token window.
const LONG_CONTEXT_BETA: &str = "context-1m-2025-08-07";
/// The model of responses Claude Code made up itself, such as API errors.
const SYNTHETIC_MODEL: &str = "<synthetic>";
/// Responses kept by message ID: Claude Code writes one response as
/// consecutive records, one per content block, each with the same usage.
const RECENT_RESPONSES: usize = 16;
/// The most of Claude Code's cached model catalog and global configuration read.
const CATALOG_BYTES: u64 = 1024 * 1024;
const ACCOUNT_BYTES: u64 = 16 * 1024 * 1024;

/// The levels Claude Code takes, lowest first.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// What Claude Code's root records say about the model, context, and usage.
#[derive(Default)]
pub struct Usage {
    model: Option<String>,
    requested: Option<String>,
    effort: Option<String>,
    turn_effort: Option<String>,
    thinking: Option<String>,
    fast: bool,
    long_context: bool,
    context: Option<u64>,
    at: Option<i64>,
    totals: Tokens,
    responses: u64,
    recent: std::collections::VecDeque<(String, Tokens)>,
    /// Claude Code's own cost for the session, until a response follows it.
    cost: Option<f64>,
    /// The model `/model` switched to since the last response, by the name
    /// Claude showed for it.
    switched: Option<String>,
}

/// What Claude Code prints when `/effort` or `/model` changes the session,
/// recorded as the command's output.
const EFFORT_SET: &str = "<local-command-stdout>Set effort level to ";
const EFFORT_AUTO: &str = "<local-command-stdout>Effort level set to auto";
const MODEL_SET: &str = "<local-command-stdout>Set model to `";

/// What one of those outputs says.
#[derive(Debug, PartialEq, Eq)]
pub enum Switch {
    /// The model, by the name Claude shows for it.
    Model(String),
    /// The level chosen, or none for the model's own.
    Effort(Option<String>),
}

/// [`Switch`] of what a command answered, without the tag it is recorded in.
pub fn switch_said(said: &str) -> Option<Switch> {
    switch(&format!("<local-command-stdout>{said}"))
}

/// What a command answered, as a session records it: a Claude without a terminal as a line of the
/// system.
fn output(record: &Value) -> Option<&str> {
    match record["type"].as_str()? {
        "user" => record["message"]["content"].as_str(),
        "system" if record["subtype"] == "local_command" => record["content"].as_str(),
        _ => None,
    }
}

fn switch(output: &str) -> Option<Switch> {
    if let Some(rest) = output.strip_prefix(EFFORT_SET) {
        let level = rest.split([' ', '<', ':']).next().unwrap_or_default();
        return (!level.is_empty()
            && level.len() <= 16
            && level.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| Switch::Effort(Some(level.to_owned())));
    }
    if output.starts_with(EFFORT_AUTO) {
        return Some(Switch::Effort(None));
    }
    let (name, _) = output.strip_prefix(MODEL_SET)?.split_once('`')?;
    let name = name.strip_suffix(" (default)").unwrap_or(name).trim();
    (!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
        .then(|| Switch::Model(name.to_owned()))
}

/// What Claude records once it compacted a conversation.
const COMPACTED: &str = "\"subtype\":\"compact_boundary\"";

fn compacted(record: &Value) -> bool {
    record["subtype"] == "compact_boundary" && record["isSidechain"] != true
}

/// How far back from its end [`recent`] reads a transcript.
const RECENT_BYTES: u64 = 256 * 1024;

/// The records of a session's transcript from the byte `from` and the time `since`
/// on, oldest first, each with where it ends.
fn recent(
    transcript: &Path,
    session_id: &str,
    from: u64,
    since: i64,
    mut each: impl FnMut(&Value, u64),
) {
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(transcript) else {
        return;
    };
    let length = file.metadata().map_or(0, |meta| meta.len());
    let mut at = from.max(length.saturating_sub(RECENT_BYTES));
    if file.seek(SeekFrom::Start(at)).is_err() {
        return;
    }
    for line in std::io::BufReader::new(file.take(RECENT_BYTES)).split(b'\n') {
        let Ok(line) = line else { break };
        at += line.len() as u64 + 1;
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if record["sessionId"] == session_id
            && info::timestamp_ms(&record).is_some_and(|written| written >= since)
        {
            each(&record, at);
        }
    }
}

/// Whether a session's transcript records a compaction that ended at `since` or later.
pub fn compacted_since(transcript: &Path, session_id: &str, since: i64) -> bool {
    let mut found = false;
    recent(transcript, session_id, 0, since, |record, _| {
        found |= record["type"] == "system" && compacted(record);
    });
    found
}

/// What `/model` and `/effort` lines a session's transcript records from the byte
/// `from` and the time `since` on, oldest first, and where the last ends.
pub fn switches(transcript: &Path, session_id: &str, from: u64, since: i64) -> (Vec<Switch>, u64) {
    let mut found = (Vec::new(), from);
    recent(transcript, session_id, from, since, |record, end| {
        if record["isSidechain"] == false
            && let Some(switch) = output(record).and_then(switch)
        {
            found.0.push(switch);
            found.1 = end;
        }
    });
    found
}

impl UsageRecords for Usage {
    fn markers(&self) -> &'static [&'static str] {
        &[
            "\"type\":\"assistant\"",
            "\"type\":\"api-request\"",
            "\"type\":\"cost-state\"",
            COMPACTED,
            EFFORT_SET,
            EFFORT_AUTO,
            MODEL_SET,
        ]
    }

    fn observe(&mut self, record: &Value, session_id: &str) {
        if record["sessionId"].as_str() != Some(session_id) {
            return;
        }
        match record["type"].as_str() {
            Some("assistant") if record["isSidechain"] == false => self.response(record),
            Some("user") if record["isSidechain"] == false => self.command(record),
            // How much is left is known with the next response: the size Claude records here
            // leaves out what goes with every request.
            Some("system") if compacted(record) => self.context = None,
            Some("system") if record["isSidechain"] == false => self.command(record),
            Some("api-request")
                if record["querySource"]
                    .as_str()
                    .is_some_and(|source| source.starts_with("repl_main_thread")) =>
            {
                self.long_context = record["params"]["betas"]
                    .as_array()
                    .is_some_and(|betas| betas.iter().any(|beta| beta == LONG_CONTEXT_BETA));
            }
            // Written when a session stops: everything it cost, side models
            // and subagents included.
            Some("cost-state") => {
                self.cost = record["totalCostUSD"]
                    .as_f64()
                    .filter(|cost| cost.is_finite() && *cost >= 0.0);
            }
            _ => {}
        }
    }

    fn info(&self, complete: bool, transcript: &Path) -> Info {
        let config = config_root(transcript);
        let catalog = config.as_deref().map(catalog).unwrap_or_default();
        // A model `/model` switched to is named as Claude showed it; the
        // catalog gives its id.
        let switched = self.switched.as_deref().map(|name| {
            catalog.iter().find(|entry| entry.name == name).map_or_else(
                || (name.to_owned(), None),
                |entry| (entry.id.clone(), Some(entry)),
            )
        });
        let id = switched
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or(self.model.as_deref());
        let listed = match &switched {
            Some((_, listed)) => *listed,
            None => id.and_then(|id| catalog.iter().find(|entry| entry.id == id)),
        };
        let model = id.map(|id| {
            let mut model = info::model(id, None);
            if let Some(name) = listed
                .map(|entry| entry.name.clone())
                .or_else(|| self.switched.clone())
            {
                model.name = name;
            }
            model.effort = self.effort.clone();
            let mut detail = Vec::new();
            if self.fast {
                detail.push("fast mode".to_owned());
            }
            if let Some(turn) = self
                .turn_effort
                .as_ref()
                .filter(|turn| self.effort.as_ref() != Some(*turn))
            {
                detail.push(format!("{turn} effort this turn"));
            }
            if let Some(thinking) = &self.thinking {
                detail.push(format!("thinking {thinking}"));
            }
            model.detail = (!detail.is_empty()).then(|| detail.join(", "));
            model
        });
        // `[1m]` is Claude Code's documented suffix for the million-token window.
        let long = self.long_context
            || [&self.requested, &self.model]
                .into_iter()
                .flatten()
                .any(|id| id.ends_with("[1m]"));
        let window = if long {
            Some(1_000_000)
        } else {
            listed.and_then(|entry| entry.window)
        };
        let account = config.as_deref().and_then(account);
        Info {
            as_of_ms: self.at,
            model,
            context: self.context.map(|used| ContextUse { used, window }),
            session: complete.then(|| self.totals.session(self.responses, self.cost)),
            limits: account
                .as_ref()
                .map(|account| account.limits.clone())
                .unwrap_or_default(),
            plan: account.and_then(|account| account.plan),
            ..Info::default()
        }
    }
}

impl Usage {
    fn response(&mut self, record: &Value) {
        let message = &record["message"];
        let usage = &message["usage"];
        let Some(model) = info::label(&message["model"]).filter(|model| model != SYNTHETIC_MODEL)
        else {
            return;
        };
        if record["isUnmetered"] == true || !usage.is_object() {
            return;
        }
        let tokens = Tokens {
            input: info::count(&usage["input_tokens"]),
            output: info::count(&usage["output_tokens"]),
            cache_read: info::count(&usage["cache_read_input_tokens"]),
            cache_write: info::count(&usage["cache_creation_input_tokens"]),
            reasoning: usage["output_tokens_details"]["thinking_tokens"].as_u64(),
        };
        let id = message["id"]
            .as_str()
            .or_else(|| record["requestId"].as_str())
            .unwrap_or_default();
        match self
            .recent
            .iter_mut()
            .find(|(seen, _)| !id.is_empty() && seen == id)
        {
            Some((_, counted)) => {
                self.totals.subtract(*counted);
                *counted = tokens;
            }
            None => {
                self.responses += 1;
                if self.recent.len() == RECENT_RESPONSES {
                    self.recent.pop_front();
                }
                self.recent.push_back((id.to_owned(), tokens));
            }
        }
        self.totals.add(tokens);
        self.cost = None;
        if self.model.as_deref() != Some(model.as_str()) {
            self.thinking = None;
        }
        if let Some(display) = info::label(&record["thinkingDisplay"]) {
            self.thinking = Some(display);
        }
        self.model = Some(model);
        self.switched = None;
        self.requested = info::label(&record["requestedModel"]);
        self.effort = info::label(&record["effort"]);
        self.turn_effort = info::label(&record["perTurnEffort"]);
        self.fast = usage["speed"] == "fast";
        self.context = Some(context_tokens(usage));
        self.at = info::timestamp_ms(record).or(self.at);
    }

    /// `/effort` and `/model` change what the next response runs with: the
    /// session shows it from Claude's own report of the change, before that
    /// response. `/model` names no effort, and Claude may change it with the model:
    /// a live session's comes from its Mod.
    fn command(&mut self, record: &Value) {
        let Some(switch) = output(record).and_then(switch) else {
            return;
        };
        match switch {
            Switch::Effort(level) => self.effort = level,
            Switch::Model(name) => {
                self.switched = Some(name);
                self.effort = None;
                self.thinking = None;
            }
        }
        self.turn_effort = None;
        self.at = info::timestamp_ms(record).or(self.at);
    }
}

/// The context a response leaves, as Claude Code counts it: the prompt and
/// the reply of its last model iteration, advisor and compaction ones aside.
fn context_tokens(usage: &Value) -> u64 {
    let prompt = |usage: &Value| {
        info::count(&usage["input_tokens"])
            + info::count(&usage["cache_creation_input_tokens"])
            + info::count(&usage["cache_read_input_tokens"])
    };
    let total = |usage: &Value| prompt(usage) + info::count(&usage["output_tokens"]);
    if prompt(usage) == 0 {
        return total(usage);
    }
    usage["iterations"]
        .as_array()
        .and_then(|iterations| {
            iterations.iter().rev().find(|iteration| {
                !matches!(
                    iteration["type"].as_str(),
                    Some("advisor_message" | "compaction")
                )
            })
        })
        .filter(|iteration| {
            matches!(
                iteration["type"].as_str(),
                Some("message" | "fallback_message")
            ) && [
                "input_tokens",
                "output_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .all(|key| iteration[*key].is_u64())
                && prompt(iteration) > 0
        })
        .map_or_else(|| total(usage), total)
}

/// Claude Code's configuration folder, holding the `projects` folder of a transcript.
pub fn config_root(transcript: &Path) -> Option<PathBuf> {
    let projects = transcript.parent()?.parent()?;
    (projects.file_name()? == "projects")
        .then(|| projects.parent().map(Path::to_path_buf))
        .flatten()
}

/// One model of Claude Code's cached catalog, or of a proxied login's list.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Listed {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) window: Option<u64>,
    /// Its default effort, and those it takes.
    pub(crate) effort: Option<String>,
    pub(crate) efforts: Vec<String>,
    /// Of the catalog Claude publishes, not the account's own.
    pub(crate) published: bool,
    pub(crate) fetched: i64,
}

/// The models Claude Code's cached catalogs list: the account's own first, which may
/// hold its organization's defaults and levels, then the published; the newest of each first.
pub(crate) fn catalog(config: &Path) -> Vec<Listed> {
    let Ok(entries) = fs::read_dir(config.join("cache/model-catalog")) else {
        return Vec::new();
    };
    let mut listed = Vec::new();
    for entry in entries.flatten().take(32) {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(value) = info::read_json(&path, CATALOG_BYTES) else {
            continue;
        };
        let fetched = value["fetchedAt"].as_i64().unwrap_or(0);
        // An account's catalog holds one configuration; the published one, for
        // each surface, a list of them or one.
        let published = &value["document"]["surfaces"]["cc"]["model_selector_config"];
        let configs = published
            .as_array()
            .map_or(std::slice::from_ref(published), Vec::as_slice);
        let own = (&value["catalog"]["config"], false);
        for (config, published) in configs.iter().map(|config| (config, true)).chain([own]) {
            for model in config["models"].as_array().into_iter().flatten() {
                // The account's `*.badges.json` lists its models again by id alone.
                let (Some(id), Some(name)) =
                    (info::label(&model["id"]), info::label(&model["name"]))
                else {
                    continue;
                };
                let entry = Listed {
                    id,
                    name,
                    window: model["runtime"]["max_input_tokens"]
                        .as_u64()
                        .or_else(|| model["context_window"].as_u64())
                        .filter(|window| *window > 0),
                    effort: info::label(&model["runtime"]["default_effort"]),
                    efforts: model["runtime"]["effort_levels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(info::label)
                        .collect(),
                    published,
                    fetched,
                };
                if entry.window.is_some() || entry.effort.is_some() || !entry.efforts.is_empty() {
                    listed.push(entry);
                }
            }
        }
    }
    listed.sort_by_key(|entry| (entry.published, std::cmp::Reverse(entry.fetched)));
    listed
}

/// The effort the model Claude shows as `name` runs at when asked for `wanted`,
/// else at its default, under `cap`: the highest it takes up to there, as Claude
/// lowers one. None for a model without effort, or in none of the catalogs
/// Claude keeps under `config`; the first that lists it counts.
pub fn effort_of(
    config: &Path,
    name: &str,
    wanted: Option<&str>,
    cap: Option<&str>,
) -> Option<String> {
    let name = name.strip_suffix(" (1M context)").unwrap_or(name);
    let entry = catalog(config)
        .into_iter()
        .find(|entry| entry.name == name)?;
    settled(&entry, wanted, cap)
}

/// [`effort_of`] of the model `entry` lists.
pub(crate) fn settled(entry: &Listed, wanted: Option<&str>, cap: Option<&str>) -> Option<String> {
    let rank = |level: &str| EFFORTS.iter().position(|known| *known == level);
    let most = rank(wanted.or(entry.effort.as_deref())?)?;
    let most = cap.and_then(rank).map_or(most, |cap| most.min(cap));
    EFFORTS[..=most]
        .iter()
        .rfind(|level| entry.efforts.iter().any(|taken| taken == *level))
        .map(|level| (*level).to_owned())
}

/// The plan and usage limits Claude Code last fetched for its signed-in account.
struct Account {
    plan: Option<String>,
    limits: Vec<Limit>,
}

/// Claude Code keeps its account in `.claude.json`: inside its configuration
/// folder when that is set, else in the home folder.
pub(crate) fn account_file(config: &Path) -> Option<PathBuf> {
    let inside = config.join(".claude.json");
    if inside.is_file() {
        return Some(inside);
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    (fs::canonicalize(home.join(".claude")).ok()? == fs::canonicalize(config).ok()?)
        .then(|| home.join(".claude.json"))
}

/// The signed-in account Claude Code keeps for configuration folder `config`.
pub(crate) fn account_json(config: &Path) -> Option<Value> {
    info::read_json(&account_file(config)?, ACCOUNT_BYTES)
}

fn account(config: &Path) -> Option<Account> {
    let value = account_json(config)?;
    let account = &value["oauthAccount"];
    let plan = info::label(&account["organizationType"]).map(|kind| {
        plan_name(
            &kind,
            account["organizationRateLimitTier"]
                .as_str()
                .unwrap_or_default(),
        )
    });
    // Claude Code drops a cache another account fetched.
    let cached = &value["cachedUsageUtilization"];
    let mut limits = Vec::new();
    if account["accountUuid"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && cached["accountUuid"] == id)
    {
        let as_of = cached["fetchedAtMs"].as_i64();
        let now = chrono::Utc::now().timestamp_millis();
        for (key, minutes, scope) in [
            ("five_hour", 300, None),
            ("seven_day", 10080, None),
            ("seven_day_opus", 10080, Some("Opus")),
            ("seven_day_sonnet", 10080, Some("Sonnet")),
        ] {
            let window = &cached["utilization"][key];
            let Some(used) = window["utilization"]
                .as_f64()
                .filter(|used| used.is_finite())
            else {
                continue;
            };
            let resets = window["resets_at"]
                .as_str()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                .map(|stamp| stamp.timestamp_millis());
            // Once a window resets, what it holds since is unknown.
            if resets.is_some_and(|resets| resets <= now) {
                continue;
            }
            limits.push(Limit {
                name: info::window_name(minutes),
                scope: scope.map(str::to_owned),
                used_percent: used,
                window_minutes: Some(minutes),
                resets_at_ms: resets,
                as_of_ms: as_of,
            });
        }
    }
    Some(Account { plan, limits })
}

/// The limits a live session's Mod read as Claude's responses reported them,
/// each as of when it last changed, as the cached ones read: a window already
/// reset is left out.
pub fn live_limits(usage: &vendetta_harness::native::Usage) -> Vec<Limit> {
    let now = chrono::Utc::now().timestamp_millis();
    usage
        .limits
        .iter()
        .filter_map(|limit| {
            let resets = limit
                .resets_at
                .as_deref()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                .map(|stamp| stamp.timestamp_millis());
            if resets.is_some_and(|resets| resets <= now) {
                return None;
            }
            let (minutes, scope) = match limit.kind.as_str() {
                "five_hour" => (Some(300), None),
                "seven_day" => (Some(10080), None),
                "seven_day_opus" => (Some(10080), Some("Opus")),
                "seven_day_sonnet" => (Some(10080), Some("Sonnet")),
                _ => (None, None),
            };
            Some(Limit {
                name: minutes.map_or_else(|| limit.kind.replace('_', " "), info::window_name),
                scope: scope.map(str::to_owned),
                used_percent: limit.used_percent,
                window_minutes: minutes,
                resets_at_ms: resets,
                as_of_ms: limit.at_ms,
            })
        })
        .collect()
}

/// The plan and limits Claude Code cached for the account of a configuration
/// folder, as a live session's helper names it.
pub fn cached_account(config: &Path) -> Option<(Option<String>, Vec<Limit>)> {
    account(config).map(|account| (account.plan, account.limits))
}

/// Adds readings of the account's limits to those already read. Of two
/// readings of the same window the newer holds, as of its time, unless it is
/// at most `SLACK` lower: a response's headers round down to whole percents,
/// Claude Code's cache comes from the usage endpoint `/usage` reads. A limit
/// can reset before its window ends, so a larger drop is the newer use. A
/// dated reading beats an undated one, which may predate a reset; of two
/// undated, the higher. Of two windows of a kind, the later one's.
pub fn merge_limits(limits: &mut Vec<Limit>, readings: Vec<Limit>) {
    // Resets stamped a fraction of a second apart are the same window's.
    const SAME: i64 = 60_000;
    const SLACK: f64 = 2.0;
    for reading in readings {
        let Some(known) = limits
            .iter_mut()
            .find(|limit| limit.name == reading.name && limit.scope == reading.scope)
        else {
            limits.push(reading);
            continue;
        };
        match (known.resets_at_ms, reading.resets_at_ms) {
            (Some(a), Some(b)) if b > a + SAME => *known = reading,
            (Some(a), Some(b)) if a > b + SAME => {}
            _ => {
                let (older, newer) = match (known.as_of_ms, reading.as_of_ms) {
                    (Some(a), Some(b)) if b >= a => (known.used_percent, reading.used_percent),
                    (Some(_), Some(_)) => (reading.used_percent, known.used_percent),
                    (Some(_), None) => (f64::NEG_INFINITY, known.used_percent),
                    (None, Some(_)) => (f64::NEG_INFINITY, reading.used_percent),
                    (None, None) => (
                        f64::NEG_INFINITY,
                        known.used_percent.max(reading.used_percent),
                    ),
                };
                known.used_percent = if older - newer > SLACK {
                    newer
                } else {
                    older.max(newer)
                };
                known.as_of_ms = known.as_of_ms.max(reading.as_of_ms);
                known.resets_at_ms = known.resets_at_ms.or(reading.resets_at_ms);
            }
        }
    }
}

/// `claude_max` with tier `default_claude_max_20x` is `max 20x`.
fn plan_name(kind: &str, tier: &str) -> String {
    let kind = kind.strip_prefix("claude_").unwrap_or(kind);
    let multiple = tier.rsplit('_').next().filter(|multiple| {
        multiple.len() >= 2
            && multiple.ends_with('x')
            && multiple[..multiple.len() - 1]
                .bytes()
                .all(|byte| byte.is_ascii_digit())
    });
    match multiple {
        Some(multiple) if tier.contains(kind) => format!("{kind} {multiple}"),
        _ => kind.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As a Claude without a terminal records them.
    #[test]
    fn a_switch_recorded_as_a_line_of_the_system_counts() {
        let mut usage = Usage::default();
        for said in [
            "Set model to `Opus 5.6` for this session only",
            "Set effort level to high (this session only)",
        ] {
            assert!(switch_said(said).is_some());
            let record = serde_json::json!({"type": "system", "subtype": "local_command", "sessionId": "s",
                "isSidechain": false, "content": format!("<local-command-stdout>{said}</local-command-stdout>")});
            usage.observe(&record, "s");
        }
        assert_eq!(usage.switched.as_deref(), Some("Opus 5.6"));
        assert_eq!(usage.effort.as_deref(), Some("high"));
        assert!(switch_said("Unknown option: silly").is_none());
    }

    #[test]
    fn limits_merge_by_window_keeping_the_newer_reading_but_for_rounding() {
        let limit = |name: &str, used: f64, resets: i64, at: Option<i64>| Limit {
            name: name.into(),
            scope: None,
            used_percent: used,
            window_minutes: None,
            resets_at_ms: Some(resets),
            as_of_ms: at,
        };
        // The cache: /usage's 63%, four minutes old.
        let mut limits = vec![
            limit("5-hour", 10.0, 1_000_000, Some(100)),
            limit("weekly", 63.0, 9_000_000, Some(100)),
        ];
        // A response a minute ago: its headers round down; a reset a fraction
        // of a second apart is the same window.
        merge_limits(
            &mut limits,
            vec![
                limit("5-hour", 9.0, 1_000_182, Some(400)),
                limit("weekly", 62.0, 9_000_182, Some(400)),
            ],
        );
        // An undated reading, which may predate a reset, loses to a dated one.
        merge_limits(&mut limits, vec![limit("weekly", 97.0, 9_000_000, None)]);
        // The 5-hour window reset: the new one's reading replaces the old's.
        merge_limits(
            &mut limits,
            vec![limit("5-hour", 1.0, 1_000_000 + 18_000_000, Some(500))],
        );
        // A reading of the window before that changes nothing.
        merge_limits(
            &mut limits,
            vec![limit("5-hour", 30.0, 1_000_000, Some(600))],
        );
        // A window the cache lacks joins.
        merge_limits(
            &mut limits,
            vec![limit("spend limit", 5.0, 9_000_000, Some(400))],
        );
        let shown: Vec<_> = limits
            .iter()
            .map(|limit| (limit.name.as_str(), limit.used_percent, limit.as_of_ms))
            .collect();
        assert_eq!(
            shown,
            [
                ("5-hour", 1.0, Some(500)),
                ("weekly", 63.0, Some(400)),
                ("spend limit", 5.0, Some(400)),
            ]
        );
    }
    #[test]
    fn a_newer_lower_reading_of_the_same_window_replaces_an_early_reset_one() {
        let limit = |used: f64, at: i64| Limit {
            name: "weekly".into(),
            scope: None,
            used_percent: used,
            window_minutes: Some(10080),
            resets_at_ms: Some(9_000_000),
            as_of_ms: Some(at),
        };
        // An idle session's headers from before the reset, then the cache after.
        let mut limits = vec![limit(97.0, 100)];
        merge_limits(&mut limits, vec![limit(3.0, 400)]);
        assert_eq!(
            (limits[0].used_percent, limits[0].as_of_ms),
            (3.0, Some(400))
        );
        // Read the other way round, the newer still holds.
        let mut limits = vec![limit(3.0, 400)];
        merge_limits(&mut limits, vec![limit(97.0, 100)]);
        assert_eq!(
            (limits[0].used_percent, limits[0].as_of_ms),
            (3.0, Some(400))
        );
        // An idle session's undated 97% loses to a dated 3%, in either order.
        let undated = Limit {
            as_of_ms: None,
            ..limit(97.0, 0)
        };
        for mut limits in [vec![limit(3.0, 400)], vec![undated.clone()]] {
            let other = if limits[0].as_of_ms.is_some() {
                undated.clone()
            } else {
                limit(3.0, 400)
            };
            merge_limits(&mut limits, vec![other]);
            assert_eq!(
                (limits[0].used_percent, limits[0].as_of_ms),
                (3.0, Some(400))
            );
        }
    }
    #[test]
    fn plans_read_as_claude_code_names_them() {
        assert_eq!(plan_name("claude_max", "default_claude_max_20x"), "max 20x");
        assert_eq!(plan_name("claude_max", "default_claude_max_5x"), "max 5x");
        assert_eq!(plan_name("claude_pro", "default_claude_pro"), "pro");
        assert_eq!(plan_name("claude_team", ""), "team");
        assert_eq!(plan_name("claude_pro", "default_claude_max_20x"), "pro");
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn live_limits_read_as_the_cached_ones_and_leave_out_reset_windows() {
        let later = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
        let usage: vendetta_harness::native::Usage = serde_json::from_value(serde_json::json!({
            "limits":[
                {"kind":"five_hour","used_percent":12.5,"resets_at":later,"at_ms":1793556969290_i64},
                {"kind":"seven_day","used_percent":60.0,"resets_at":"2020-01-01T00:00:00Z","at_ms":null},
                {"kind":"seven_day_opus","used_percent":25.0,"resets_at":later,"at_ms":null},
                {"kind":"seven_day_sonnet","used_percent":10.0,"resets_at":later,"at_ms":null},
                {"kind":"spend_limit","used_percent":101.0,"resets_at":null,"at_ms":null},
            ],
            "cost_usd":null,
        }))
        .unwrap();
        let limits = live_limits(&usage);
        let shown: Vec<_> = limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.scope.as_deref(),
                    limit.used_percent,
                    limit.window_minutes,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("5-hour", None, 12.5, Some(300), Some(1793556969290)),
                ("weekly", Some("Opus"), 25.0, Some(10080), None),
                ("weekly", Some("Sonnet"), 10.0, Some(10080), None),
                ("spend limit", None, 101.0, None, None),
            ]
        );
        assert!(limits[0].resets_at_ms.is_some() && limits[3].resets_at_ms.is_none());
    }
}
