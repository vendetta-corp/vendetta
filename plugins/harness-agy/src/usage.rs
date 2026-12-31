//! A conversation's model, context, and tokens from its transcript's model
//! responses, and the account's quota from `agy usage --json`, read in the
//! background every few minutes.

use crate::{
    cached::{self, Cached},
    split_choice,
};
use serde_json::Value;
use std::{path::Path, time::Duration};
use vendetta_harness::{
    UsageRecords,
    usage::{ContextUse, Info, Limit, Tokens},
};

/// agy's quota, read at most this often.
pub(crate) static QUOTA: Cached = Cached::new(
    || cached::run(&["usage", "--json"]),
    Duration::from_secs(300),
);

#[derive(Default)]
pub struct Usage {
    model: Option<String>,
    context: Option<ContextUse>,
    totals: Tokens,
    responses: u64,
    at: Option<i64>,
}

impl UsageRecords for Usage {
    fn markers(&self) -> &'static [&'static str] {
        &["\"type\":\"PLANNER_RESPONSE\""]
    }

    fn observe(&mut self, record: &Value, _session_id: &str) {
        if record["type"] != "PLANNER_RESPONSE" || record["status"] != "DONE" {
            return;
        }
        let count = |key: &str| record[key].as_u64();
        let (Some(input), Some(output)) = (count("input_tokens"), count("output_tokens")) else {
            return;
        };
        let cache_read = count("cache_read_tokens").unwrap_or(0);
        if let Some(model) = record["model"].as_str().filter(|model| model.len() <= 128) {
            self.model = Some(model.to_owned());
        }
        self.totals.add(Tokens {
            input,
            output,
            cache_read,
            cache_write: 0,
            reasoning: None,
        });
        self.responses += 1;
        self.context = Some(ContextUse {
            used: input.saturating_add(cache_read).saturating_add(output),
            window: None,
        });
        self.at = record["created_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis())
            .or(self.at);
    }

    fn info(&self, complete: bool, _transcript: &Path) -> Info {
        let offered = crate::models(&crate::read(&crate::MODELS));
        Info {
            as_of_ms: self.at,
            model: self.model.as_deref().map(|tag| {
                let (id, effort) = split_choice(tag);
                let mut model = vendetta_harness::usage::model(id, Some("google".into()));
                if let Some(listed) = offered.iter().find(|listed| listed.id == id) {
                    model.name.clone_from(&listed.name);
                }
                model.effort = effort.map(str::to_owned);
                model
            }),
            context: self.context,
            session: complete.then(|| self.totals.session(self.responses, None)),
            limits: QUOTA
                .get()
                .map(|read| limits(&read.text, read.at, chrono::Utc::now().timestamp_millis()))
                .unwrap_or_default(),
            ..Info::default()
        }
    }
}

/// `agy usage --json`'s buckets as limits: each group's windows, used as
/// what remains is not, those whose reset has passed left out.
pub fn limits(text: &str, as_of_ms: i64, now: i64) -> Vec<Limit> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let groups = value["command"]["data"]["groups"].as_array();
    groups
        .into_iter()
        .flatten()
        .take(8)
        .flat_map(|group| {
            let scope = group["name"]
                .as_str()
                .map(|name| name.chars().take(64).collect());
            group["buckets"]
                .as_array()
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(move |bucket| {
                    let remaining = bucket["remaining_fraction"].as_f64()?;
                    if !(0.0..=1.0).contains(&remaining) {
                        return None;
                    }
                    let resets_at_ms = bucket["reset_time"]
                        .as_str()
                        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                        .map(|at| at.timestamp_millis());
                    if resets_at_ms.is_some_and(|resets| resets <= now) {
                        return None;
                    }
                    let window_minutes = match bucket["window"].as_str() {
                        Some("weekly") => Some(7 * 24 * 60),
                        Some("daily") => Some(24 * 60),
                        Some("5h") => Some(300),
                        _ => None,
                    };
                    let name = match bucket["window"].as_str() {
                        Some("weekly") => "Weekly".to_owned(),
                        Some("daily") => "Daily".to_owned(),
                        Some("5h") => "5-hour".to_owned(),
                        _ => bucket["name"].as_str()?.chars().take(64).collect(),
                    };
                    Some(Limit {
                        name,
                        scope: scope.clone(),
                        used_percent: ((1.0 - remaining) * 1000.0).round() / 10.0,
                        window_minutes,
                        resets_at_ms,
                        as_of_ms: Some(as_of_ms),
                    })
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_add_up_and_the_last_is_the_context() {
        let mut usage = Usage::default();
        let response = |input, cache, output| {
            serde_json::json!({"type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-08T19:52:21Z", "model": "gemini-4-hydrogen-high",
                "input_tokens": input, "cache_read_tokens": cache, "output_tokens": output})
        };
        usage.observe(&response(15629, 0, 64), "s");
        usage.observe(&response(2150, 13580, 211), "s");
        usage.observe(&serde_json::json!({"type": "USER_INPUT"}), "s");
        assert_eq!(usage.responses, 2);
        assert_eq!(usage.totals.input, 17779);
        assert_eq!(usage.totals.cache_read, 13580);
        assert_eq!(usage.context.as_ref().unwrap().used, 2150 + 13580 + 211);
        assert_eq!(usage.model.as_deref(), Some("gemini-4-hydrogen-high"));
        let model = usage.info(false, Path::new("")).model.unwrap();
        assert_eq!(
            (&*model.id, model.effort.as_deref()),
            ("gemini-4-hydrogen", Some("high"))
        );
    }

    #[test]
    fn the_quota_reads_as_used_percent_until_it_resets() {
        let text = r#"{"command":{"name":"usage","data":{"groups":[{"name":"Gemini Models",
            "buckets":[
                {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly",
                "remaining_fraction":0.25,"reset_time":"2026-12-15T19:51:45Z"},
                {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h",
                "remaining_fraction":0.4,"reset_time":"2026-12-09T01:00:00Z"}
            ]}]}}}"#;
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-08T20:00:00Z")
            .unwrap()
            .timestamp_millis();
        let limits = limits(text, now, now);
        assert_eq!(limits.len(), 2);
        assert_eq!(limits[0].name, "Weekly");
        assert_eq!(limits[0].scope.as_deref(), Some("Gemini Models"));
        assert_eq!(limits[0].used_percent, 75.0);
        assert_eq!(limits[0].window_minutes, Some(10080));
        assert_eq!(limits[1].name, "5-hour");
        assert_eq!(limits[1].scope.as_deref(), Some("Gemini Models"));
        assert_eq!(limits[1].used_percent, 60.0);
        assert_eq!(limits[1].window_minutes, Some(300));
        let later = now + 8 * 24 * 3600 * 1000;
        assert!(super::limits(text, now, later).is_empty());
        assert!(super::limits("not json", now, now).is_empty());
    }
}
