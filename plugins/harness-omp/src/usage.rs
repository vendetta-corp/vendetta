//! What an omp session says about the model, context, and usage.

use serde_json::Value;
use std::path::Path;
use vendetta_harness::{
    UsageRecords,
    usage::{self as info, ContextUse, Info, Limit, Tokens},
};

/// What an OMP session says about the model, context, and usage.
#[derive(Default)]
pub(crate) struct Usage {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    tier: Option<String>,
    at: Option<i64>,
    context: Option<u64>,
    totals: Tokens,
    cost: Option<f64>,
    responses: u64,
}

impl UsageRecords for Usage {
    fn markers(&self) -> &'static [&'static str] {
        &[
            "\"role\":\"assistant\"",
            "\"type\":\"model_change\"",
            "\"type\":\"thinking_level_change\"",
            "\"type\":\"model_usage\"",
            "\"type\":\"compaction\"",
        ]
    }

    fn observe(&mut self, record: &Value, _: &str) {
        match record["type"].as_str() {
            Some("message") if record["message"]["role"] == "assistant" => {
                let message = &record["message"];
                if let Some(model) = info::label(&message["model"]) {
                    self.provider = info::label(&message["provider"]);
                    self.model = Some(model);
                }
                self.tier = info::label(&message["serviceTier"]);
                self.at = info::timestamp_ms(record).or(self.at);
                let usage = &message["usage"];
                if usage.is_object() {
                    self.spend(usage);
                    self.responses += 1;
                    // OMP measures context from its last complete response.
                    if !matches!(message["stopReason"].as_str(), Some("aborted" | "error")) {
                        self.context = Some(context_tokens(usage));
                    }
                }
            }
            Some("model_change") => {
                if let Some(changed) = info::label(&record["model"]) {
                    let (provider, model) = changed
                        .split_once('/')
                        .map_or((None, changed.as_str()), |(provider, model)| {
                            (Some(provider), model)
                        });
                    self.provider = provider.map(str::to_owned);
                    self.model = Some(model.to_owned());
                    self.tier = None;
                    self.at = info::timestamp_ms(record).or(self.at);
                }
            }
            Some("thinking_level_change") => self.effort = info::label(&record["thinkingLevel"]),
            // How much is left is known with the next response.
            Some("compaction") => self.context = None,
            // Side models the session called, such as for memory.
            Some("model_usage") if record["usage"].is_object() => self.spend(&record["usage"]),
            _ => {}
        }
    }

    fn info(&self, complete: bool, _: &Path) -> Info {
        let model = self.model.as_deref().map(|id| {
            let mut model = info::model(id, self.provider.clone());
            model.effort = self.effort.clone();
            model.detail = self
                .tier
                .as_deref()
                .filter(|tier| *tier != "default")
                .map(|tier| format!("{tier} tier"));
            model
        });
        let (plan, limits) = self
            .provider
            .as_deref()
            .map(|provider| {
                plan_limits(
                    &vendetta_protocol_rt::state_directory().join("omp-limits.json"),
                    provider,
                    chrono::Utc::now().timestamp_millis(),
                )
            })
            .unwrap_or_default();
        // OMP's sessions name no window; its extension lists each model's.
        let window = self
            .provider
            .as_deref()
            .zip(self.model.as_deref())
            .and_then(|(provider, model)| {
                crate::models::window(&crate::models::path(), &format!("{provider}/{model}"))
            });
        Info {
            as_of_ms: self.at,
            model,
            plan,
            limits,
            context: self.context.map(|used| ContextUse { used, window }),
            session: complete.then(|| self.totals.session(self.responses, self.cost)),
            ..Info::default()
        }
    }
}

impl Usage {
    fn spend(&mut self, usage: &Value) {
        self.totals.add(Tokens {
            input: info::count(&usage["input"]),
            output: info::count(&usage["output"]),
            cache_read: info::count(&usage["cacheRead"]),
            cache_write: info::count(&usage["cacheWrite"]),
            reasoning: usage["reasoningTokens"].as_u64(),
        });
        if let Some(cost) = usage["cost"]["total"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
        {
            *self.cost.get_or_insert(0.0) += cost;
        }
    }
}

/// The plan and limits of `provider`'s account that omp's extension last read
/// from omp's usage reports (`omp-limits.json`), those already reset left out.
pub(crate) fn plan_limits(path: &Path, provider: &str, now: i64) -> (Option<String>, Vec<Limit>) {
    use std::io::Read;
    let mut text = String::new();
    let Ok(file) = std::fs::File::open(path) else {
        return (None, Vec::new());
    };
    if file.take(1 << 18).read_to_string(&mut text).is_err() || text.len() >= 1 << 18 {
        return (None, Vec::new());
    }
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return (None, Vec::new());
    };
    let account = &value[provider];
    let one_line = |text: &str, max: usize| {
        !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
    };
    let plan = account["plan"]
        .as_str()
        .filter(|plan| one_line(plan, 64))
        .map(str::to_owned);
    let as_of = account["as_of_ms"].as_i64().filter(|at| *at > 0);
    let limits = account["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(|limit| {
            let used = limit["used_percent"]
                .as_f64()
                .filter(|used| used.is_finite() && (0.0..=1000.0).contains(used))?;
            let resets = limit["resets_at_ms"].as_i64();
            if resets.is_some_and(|resets| resets <= now) {
                return None;
            }
            let minutes = limit["window_minutes"]
                .as_u64()
                .filter(|minutes| *minutes > 0);
            let name = match minutes {
                Some(minutes) => info::window_name(minutes),
                None => limit["name"]
                    .as_str()
                    .filter(|name| one_line(name, 128))?
                    .to_owned(),
            };
            Some(Limit {
                name,
                scope: limit["scope"]
                    .as_str()
                    .filter(|scope| one_line(scope, 128))
                    .map(str::to_owned),
                used_percent: used,
                window_minutes: minutes,
                resets_at_ms: resets,
                as_of_ms: as_of,
            })
        })
        .collect();
    (plan, limits)
}

/// The context a response leaves, as OMP counts it: its recorded context
/// tokens, else every token but orchestration's.
fn context_tokens(usage: &Value) -> u64 {
    if let Some(tokens) = usage
        .get("contextTokens")
        .filter(|tokens| tokens.is_number())
    {
        return info::count(tokens);
    }
    let total = match info::count(&usage["totalTokens"]) {
        0 => {
            info::count(&usage["input"])
                + info::count(&usage["output"])
                + info::count(&usage["cacheRead"])
                + info::count(&usage["cacheWrite"])
        }
        total => total,
    };
    let orchestration = &usage["orchestration"];
    total.saturating_sub(
        info::count(&orchestration["input"])
            + info::count(&orchestration["output"])
            + info::count(&orchestration["cacheRead"]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_limits_read_the_providers_account_leaving_out_reset_and_bad_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-limits.json");
        assert_eq!(plan_limits(&path, "anthropic", 0), (None, Vec::new()));
        std::fs::write(
            &path,
            serde_json::json!({
                "anthropic": {"as_of_ms": 5, "plan": "max", "limits": [
                    {"name": "5 hours", "used_percent": 42.5, "window_minutes": 300, "resets_at_ms": 200},
                    {"name": "Weekly", "scope": "claude-opus-5-5", "used_percent": 10.0, "window_minutes": 10080},
                    {"name": "Old", "used_percent": 100.0, "resets_at_ms": 50},
                    {"name": "Spend", "used_percent": 7.0},
                    {"name": "bad\u{7}", "used_percent": 1.0},
                    {"name": "NaN", "used_percent": "x"},
                ]},
                "openai-codex": {"as_of_ms": 6, "limits": [{"name": "30 days", "used_percent": 1.0}]},
            })
            .to_string(),
        )
        .unwrap();
        let (plan, limits) = plan_limits(&path, "anthropic", 100);
        assert_eq!(plan.as_deref(), Some("max"));
        let read: Vec<_> = limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.scope.as_deref(),
                    limit.used_percent,
                    limit.resets_at_ms,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                ("5-hour", None, 42.5, Some(200), Some(5)),
                ("weekly", Some("claude-opus-5-5"), 10.0, None, Some(5)),
                ("Spend", None, 7.0, None, Some(5)),
            ]
        );
        assert_eq!(plan_limits(&path, "google", 100), (None, Vec::new()));
    }
}
