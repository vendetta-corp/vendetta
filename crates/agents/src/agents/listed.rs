//! An agent as a listing shows it, before the worker reads its records: the
//! Master's shown name, a handle that went stale, and whether a listed agent
//! is quiet.

use serde_json::Value;

/// The Master's name wherever Vendetta shows it, whatever its conversation's.
pub const MASTER: &str = "Master";

/// A handle's agent is gone, or its pid runs another program now (a wrapper
/// that exec'd its provider): nothing reached it, and a new listing names it
/// again if it still runs.
#[derive(Debug)]
pub struct Stale;

impl std::fmt::Display for Stale {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Agent closed or restarted; refresh list_agents")
    }
}

impl std::error::Error for Stale {}

/// Whether a call was refused before anything reached its agent because the
/// agent may have moved to a new handle, as one naming its conversation does:
/// it is found again by a new listing.
pub fn moved(answer: &anyhow::Result<Value>) -> bool {
    let stale = Stale.to_string();
    match answer {
        Ok(answer) => {
            answer["submitted"] == false
                && answer["prompt"].is_null()
                && matches!(answer["reason"].as_str(), Some(reason) if reason == "unavailable" || reason == stale)
        }
        Err(error) => {
            !vendetta_protocol_rt::uncertain(error) && format!("{error:#}").contains(&stale)
        }
    }
}

/// `idle_state` as a listing shows it, before the worker reads the Mod's
/// records: idle or waiting with no question, or unknown because its Mod
/// stopped reporting, which `idle_agent_status` judges by the state it last
/// knew.
pub fn listed_quiet(agent: &Value) -> bool {
    agent["question_pending"] != true
        && match agent["state"].as_str() {
            Some("idle" | "input") => true,
            Some("unknown") => agent["bridge_stale_ms"].is_i64(),
            _ => false,
        }
}

/// A stale Mod's last known state stops an agent only once it has been
/// stale longer than the idle timeout; any other agent passes.
pub fn stale_long_enough(agent: &Value, timeout_ms: i64, now_ms: i64) -> bool {
    agent["state"] != "unknown"
        || agent["bridge_stale_ms"]
            .as_i64()
            .is_some_and(|at| now_ms.saturating_sub(at) >= timeout_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_listed_agent_is_quiet_idle_or_with_its_mod_stale_and_stops_once_stale_long_enough() {
        let agent = |state: &str, stale: Option<i64>, question: bool| {
            let mut agent = json!({"state": state, "question_pending": question});
            if let Some(at) = stale {
                agent["bridge_stale_ms"] = json!(at);
            }
            agent
        };
        assert!(listed_quiet(&agent("idle", None, false)));
        assert!(listed_quiet(&agent("input", None, false)));
        assert!(!listed_quiet(&agent("idle", None, true)));
        assert!(!listed_quiet(&agent("running", None, false)));
        // Unknown alone is never quiet; with its Mod stale it is, for the worker to judge.
        assert!(!listed_quiet(&agent("unknown", None, false)));
        assert!(listed_quiet(&agent("unknown", Some(1_000), false)));
        assert!(!listed_quiet(&agent("unknown", Some(1_000), true)));
        // Stale for less than the timeout, it waits; any other state passes.
        assert!(!stale_long_enough(
            &agent("unknown", Some(1_000), false),
            10_000,
            5_000
        ));
        assert!(stale_long_enough(
            &agent("unknown", Some(1_000), false),
            10_000,
            11_000
        ));
        assert!(stale_long_enough(&agent("idle", None, false), 10_000, 0));
    }
}
