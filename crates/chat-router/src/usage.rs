//! `/usage` (and `/cost`, `/stats`, `/context`): the chat's agent's model,
//! context, session tokens and cost, and its plan's limits, as the worker's
//! `agent_info` reads them from the agent's own records. Answered here, so a
//! provider's own usage panel never opens in its terminal.
use super::*;

impl Router {
    pub(super) fn usage_command(&mut self, destination: &Destination) -> Result<()> {
        let topic = self.state.topics.iter().find(|topic| {
            topic.destination.as_ref() == Some(destination) && !topic.deleted && !topic.superseded
        });
        let key = match topic {
            Some(topic) => Some(topic.conversation_key.clone()),
            None if destination.thread.is_none() => {
                let agents = self.discover()?;
                self.master(&agents)
                    .map(|master| master.conversation_key.clone())
            }
            None => None,
        };
        let Some(key) = key else {
            return self.notice(destination, "Use /usage inside an agent's chat.");
        };
        let info = match self.call("agent_info", json!({"conversation_key": key})) {
            Ok(info) => info,
            Err(error) => {
                return self.notice(destination, &format!("Usage couldn't be read: {error}"));
            }
        };
        let name = self
            .harnesses()
            .name(info["provider"].as_str().unwrap_or_default());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        self.notice(destination, &usage_text(&info, &name, now))
    }
}

/// Past this a limit says how old its figure is.
const FRESH_MS: i64 = 2 * 60_000;

/// `agent_info`'s reply as the chat reads it; `harness` is the provider's
/// name as the apps write it.
pub(crate) fn usage_text(info: &Value, harness: &str, now_ms: i64) -> String {
    if info["supported"] != true {
        return format!("Vendetta can't read usage for {harness} agents yet.");
    }
    let mut lines = Vec::new();
    let model = &info["model"];
    let model_name = text(&model["name"]).or_else(|| text(&model["id"]));
    let mut line = format!(
        "Model: {}",
        model_name.unwrap_or_else(|| "not recorded".into())
    );
    if let Some(effort) = text(&model["effort"]) {
        line.push_str(&format!(" · {effort} effort"));
    }
    lines.push(line);
    let context = &info["context"];
    lines.push(
        match (context["used"].as_u64(), context["window"].as_u64()) {
            (Some(used), Some(window)) if window > 0 => format!(
                "Context: {} of {} tokens · {}%",
                tokens(used),
                tokens(window),
                ((used as f64 / window as f64) * 100.0).round() as u64
            ),
            (Some(used), _) => format!("Context: {} tokens", tokens(used)),
            _ => "Context: not recorded".into(),
        },
    );
    let session = &info["session"];
    if session.is_object() {
        let count = |field: &str| session[field].as_u64().unwrap_or(0);
        let mut line = format!(
            "This session: {} in, {} out, {} cache read, {} cache write · {} responses",
            tokens(count("input")),
            tokens(count("output")),
            tokens(count("cache_read")),
            tokens(count("cache_write")),
            count("responses")
        );
        if let Some(cost) = session["cost_usd"].as_f64().filter(|cost| *cost >= 0.0) {
            line.push_str(&format!(" · {}", dollars(cost)));
        }
        lines.push(line);
    } else {
        lines.push("This session: not recorded".into());
    }
    let limits = info["limits"].as_array().cloned().unwrap_or_default();
    if !limits.is_empty() {
        lines.push("Limits:".into());
    } else if text(&info["plan"]).is_some() {
        lines.push("Limits: not known yet, they come with the next answer".into());
    }
    for limit in &limits {
        let Some(used) = limit["used_percent"].as_f64() else {
            continue;
        };
        let mut label = capitalized(&text(&limit["name"]).unwrap_or_else(|| "Limit".into()));
        if let Some(scope) = text(&limit["scope"]) {
            label.push_str(&format!(" ({scope})"));
        }
        let mut line = format!("• {label}: {}% used", used.round().max(0.0) as u64);
        if let Some(at) = limit["resets_at_ms"].as_i64() {
            match vendetta_kit::words::countdown(at, now_ms).as_str() {
                "now" => line.push_str(" · resets now"),
                left => line.push_str(&format!(" · resets in {left}")),
            }
        }
        match limit["as_of_ms"].as_i64() {
            Some(at) if now_ms - at <= FRESH_MS => {}
            Some(at) => match vendetta_kit::words::countdown(now_ms, at).as_str() {
                "now" => {}
                old => line.push_str(&format!(" · as of {old} ago")),
            },
            None => line.push_str(" · age unknown"),
        }
        lines.push(line);
    }
    if let Some(plan) = text(&info["plan"]) {
        lines.push(format!("Plan: {}", vendetta_kit::words::plan_name(&plan)));
    }
    if info["credits"].is_object() {
        let credits = &info["credits"];
        lines.push(match text(&credits["balance"]) {
            Some(balance) => format!("Credits: {balance}"),
            None if credits["unlimited"] == true => "Credits: unlimited".into(),
            None => "Credits: none".into(),
        });
    }
    lines.join("\n")
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A token count, briefly: 340, 12.3k, 713k, 4.5M; never rounded up.
fn tokens(n: u64) -> String {
    for (scale, unit) in [(1_000_000_000u64, "B"), (1_000_000, "M"), (1_000, "k")] {
        if n < scale {
            continue;
        }
        let tenths = n * 10 / scale;
        if tenths >= 1000 {
            return format!("{}{unit}", n / scale);
        }
        return match tenths % 10 {
            0 => format!("{}{unit}", tenths / 10),
            rest => format!("{}.{rest}{unit}", tenths / 10),
        };
    }
    n.to_string()
}

fn dollars(usd: f64) -> String {
    if usd > 0.0 && usd < 0.005 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn usage_reads_as_the_apps_usage_view_says_it() {
        let info = json!({
            "provider": "claude",
            "supported": true,
            "model": {"id": "claude-opus-5-5", "name": "Opus 5.5", "effort": "medium"},
            "context": {"used": 713_400, "window": 1_000_000},
            "session": {"input": 12_345, "output": 4_500, "cache_read": 1_200_000,
                        "cache_write": 30_000, "reasoning": null, "cost_usd": 1.234, "responses": 42},
            "limits": [
                {"name": "5-hour", "scope": null, "used_percent": 42.4, "window_minutes": 300,
                 "resets_at_ms": NOW + 2 * 3_600_000 + 10 * 60_000, "as_of_ms": NOW},
                {"name": "weekly", "scope": "Opus", "used_percent": 17.0, "window_minutes": 10080,
                 "resets_at_ms": null, "as_of_ms": null},
                {"name": "weekly", "scope": null, "used_percent": 9.0, "window_minutes": 10080,
                 "resets_at_ms": null, "as_of_ms": NOW - 3 * 3_600_000},
            ],
            "plan": "max 20x",
            "credits": null,
        });
        assert_eq!(
            usage_text(&info, "Claude", NOW),
            "Model: Opus 5.5 · medium effort\n\
             Context: 713k of 1M tokens · 71%\n\
             This session: 12.3k in, 4.5k out, 1.2M cache read, 30k cache write · 42 responses · $1.23\n\
             Limits:\n\
             • 5-hour: 42% used · resets in 2h 10m\n\
             • Weekly (Opus): 17% used · age unknown\n\
             • Weekly: 9% used · as of 3h ago\n\
             Plan: Max 20x"
        );
    }

    #[test]
    fn what_is_not_recorded_says_so() {
        let info = json!({"provider": "claude", "supported": true, "model": null,
                          "context": null, "session": null, "limits": [], "plan": null, "credits": null});
        assert_eq!(
            usage_text(&info, "Claude", NOW),
            "Model: not recorded\nContext: not recorded\nThis session: not recorded"
        );
        let mut planned = info.clone();
        planned["plan"] = json!("max 20x");
        assert!(
            usage_text(&planned, "Claude", NOW).ends_with(
                "\nLimits: not known yet, they come with the next answer\nPlan: Max 20x"
            )
        );
        let unsupported = json!({"provider": "agy", "supported": false});
        assert_eq!(
            usage_text(&unsupported, "Antigravity", NOW),
            "Vendetta can't read usage for Antigravity agents yet."
        );
    }
}
