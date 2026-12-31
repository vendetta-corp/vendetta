//! Local non-secret usage cache readers (`.claude.json`, `omp-limits.json`) and limit parsing.

use super::{account_key_from_value, account_source_from_str, one_line};
use crate::format;
use crate::model::{AccountSource, ClaudeAccount, LimitWindow, OmpAccount};
use serde_json::Value;
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

const MAX_CLAUDE_JSON_BYTES: u64 = 16 * 1024 * 1024;

fn read_json_bounded(path: &Path, limit: u64) -> Option<Value> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn parse_limits(value: &Value, now_ms: i64) -> Vec<LimitWindow> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(|l| {
            let name = l["name"].as_str().and_then(|s| one_line(s, 64))?;
            let used = l["used_percent"].as_f64().filter(|u| u.is_finite())?;
            let resets_at_ms = l["resets_at_ms"].as_i64().filter(|t| *t > 0);
            if resets_at_ms.is_some_and(|r| r <= now_ms) {
                return None;
            }
            Some(LimitWindow {
                name,
                scope: l["scope"].as_str().and_then(|s| one_line(s, 64)),
                used_percent: used,
                window_minutes: l["window_minutes"].as_u64().filter(|m| *m > 0),
                resets_at_ms,
                as_of_ms: l["as_of_ms"].as_i64().filter(|t| *t > 0),
            })
        })
        .collect()
}

/// Same merge semantics as `plugins/harness-claude/src/usage.rs::merge_limits`.
pub fn merge_limits(limits: &mut Vec<LimitWindow>, readings: Vec<LimitWindow>) {
    const SAME: i64 = 60_000;
    const SLACK: f64 = 2.0;
    for reading in readings {
        let Some(known) = limits.iter_mut().find(|l| {
            l.scope == reading.scope
                && (l.name.eq_ignore_ascii_case(&reading.name)
                    || (l.window_minutes.is_some() && l.window_minutes == reading.window_minutes))
        }) else {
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

/// Reads non-secret `.claude.json` usage cache from standard config locations.
/// Never reads `.credentials.json`.
pub fn read_claude_local(
    home: Option<&Path>,
    config_dir: Option<&Path>,
    now_ms: i64,
) -> Vec<ClaudeAccount> {
    let mut candidates = Vec::new();
    if let Some(dir) = config_dir {
        candidates.push(dir.join(".claude.json"));
    }
    if let Some(home) = home {
        candidates.push(home.join(".claude/.claude.json"));
        candidates.push(home.join(".claude.json"));
    }
    let mut seen_paths = BTreeSet::new();
    let mut out = Vec::new();
    for path in candidates {
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_paths.insert(canon) {
            continue;
        }
        let Some(value) = read_json_bounded(&path, MAX_CLAUDE_JSON_BYTES) else {
            continue;
        };
        if let Some(acc) = parse_claude_json(&value, now_ms) {
            out.push(acc);
        }
    }
    out
}

pub fn parse_claude_json(value: &Value, now_ms: i64) -> Option<ClaudeAccount> {
    let account = &value["oauthAccount"];
    let uuid = account["accountUuid"].as_str().filter(|s| !s.is_empty())?;
    let plan = account["organizationType"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|kind| {
            claude_plan_name(
                kind,
                account["organizationRateLimitTier"]
                    .as_str()
                    .unwrap_or_default(),
            )
        });
    let cached = &value["cachedUsageUtilization"];
    let mut limits = Vec::new();
    if cached["accountUuid"] == uuid {
        let as_of = cached["fetchedAtMs"].as_i64().filter(|t| *t > 0);
        for (key, name, minutes, scope) in [
            ("five_hour", "5-hour", 300_u64, None),
            ("seven_day", "weekly", 10080_u64, None),
            ("seven_day_opus", "weekly", 10080_u64, Some("Opus")),
            ("seven_day_sonnet", "weekly", 10080_u64, Some("Sonnet")),
        ] {
            let window = &cached["utilization"][key];
            let Some(used) = window["utilization"].as_f64().filter(|u| u.is_finite()) else {
                continue;
            };
            let resets_at_ms = window["resets_at"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis());
            if resets_at_ms.is_some_and(|r| r <= now_ms) {
                continue;
            }
            limits.push(LimitWindow {
                name: name.to_owned(),
                scope: scope.map(str::to_owned),
                used_percent: used,
                window_minutes: Some(minutes),
                resets_at_ms,
                as_of_ms: as_of,
            });
        }
    }
    if plan.is_none() && limits.is_empty() {
        return None;
    }
    let account_key = account_key_from_value(account);
    Some(ClaudeAccount {
        person: None,
        source: AccountSource::Own,
        plan,
        harnesses: vec!["Claude Code".into()],
        account_key,
        email: account["emailAddress"]
            .as_str()
            .and_then(|email| one_line(email, 254)),
        limits,
    })
}

fn claude_plan_name(kind: &str, tier: &str) -> String {
    let kind = kind.strip_prefix("claude_").unwrap_or(kind);
    let multiple = tier.rsplit('_').next().filter(|multiple| {
        multiple.len() >= 2
            && multiple.ends_with('x')
            && multiple[..multiple.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit())
    });
    match multiple {
        Some(multiple) if tier.contains(kind) => format!("{kind} {multiple}"),
        _ => kind.to_owned(),
    }
}

/// Reads `$XDG_STATE_HOME/vendetta/omp-limits.json`.
pub fn read_omp_limits(path: &Path, now_ms: i64) -> Vec<OmpAccount> {
    let Some(value) = read_json_bounded(path, 256 * 1024) else {
        return Vec::new();
    };
    let Some(obj) = value.as_object() else {
        return Vec::new();
    };
    let mut accounts = Vec::new();
    for (provider, account) in obj.iter().take(16) {
        let plan = account["plan"].as_str().and_then(|s| one_line(s, 64));
        let as_of_ms = account["as_of_ms"].as_i64().filter(|t| *t > 0);
        let limits: Vec<LimitWindow> = account["limits"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|limit| {
                let used = limit["used_percent"]
                    .as_f64()
                    .filter(|u| u.is_finite() && (0.0..=1000.0).contains(u))?;
                let resets = limit["resets_at_ms"].as_i64().filter(|t| *t > 0);
                if resets.is_some_and(|r| r <= now_ms) {
                    return None;
                }
                let minutes = limit["window_minutes"].as_u64().filter(|m| *m > 0);
                let name = match minutes {
                    Some(m) => window_name(m),
                    None => limit["name"].as_str().and_then(|s| one_line(s, 64))?,
                };
                Some(LimitWindow {
                    name,
                    scope: limit["scope"].as_str().and_then(|s| one_line(s, 64)),
                    used_percent: used,
                    window_minutes: minutes,
                    resets_at_ms: resets,
                    as_of_ms,
                })
            })
            .collect();
        if limits.is_empty() && plan.is_none() {
            continue;
        }
        let source = account["source"].as_str().map(account_source_from_str);
        let account_key = account_key_from_value(account);
        accounts.push(OmpAccount {
            provider: provider.clone(),
            label: format::provider_name(provider),
            plan,
            as_of_ms,
            source,
            account_key,
            harnesses: vec!["omp".into()],
            limits,
        });
    }
    accounts
}

fn window_name(minutes: u64) -> String {
    match minutes {
        300 => "5-hour".into(),
        1440 => "daily".into(),
        10080 => "weekly".into(),
        40320..=44640 => "monthly".into(),
        _ if minutes.is_multiple_of(1440) => format!("{}-day", minutes / 1440),
        _ if minutes.is_multiple_of(60) => format!("{}-hour", minutes / 60),
        _ => format!("{minutes}-minute"),
    }
}
