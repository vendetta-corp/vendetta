//! What an omp session says about the model, context, and usage.

use serde_json::Value;
use std::path::Path;
use vendetta_provider::{
    UsageRecords,
    usage::{self as info, ContextUse, Info, Model, Tokens},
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
            // Side models the session called, such as for memory.
            Some("model_usage") if record["usage"].is_object() => self.spend(&record["usage"]),
            _ => {}
        }
    }

    fn info(&self, complete: bool, _: &Path) -> Info {
        let model = self.model.as_deref().map(|id| {
            let mut model = Model::new(id);
            model.served_by(self.provider.clone());
            model.effort = self.effort.clone();
            model.detail = self
                .tier
                .as_deref()
                .filter(|tier| *tier != "default")
                .map(|tier| format!("{tier} tier"));
            model
        });
        Info {
            as_of_ms: self.at,
            model,
            // OMP's model windows live only in its SQLite model cache.
            context: self.context.map(|used| ContextUse { used, window: None }),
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
