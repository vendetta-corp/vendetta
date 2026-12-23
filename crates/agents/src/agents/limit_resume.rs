//! `[harnesses] resume_after_limit`: an agent whose turn ended on its
//! provider's usage limit is prompted, as the worker, to continue once that
//! limit has reset, once per limit, on its own watched thread.

use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

/// What the worker sends an agent whose usage limit has reset.
pub const PROMPT: &str = "Your usage limit has reset. Continue where you left off, \
     without repeating work you already finished.";
/// The sender the agent's chat shows.
const NAME: &str = "Usage limit reset";
/// How long after its reset an agent is prompted: the provider's clock may lag.
const GRACE: Duration = Duration::from_secs(60);
/// How often listings are read while resuming is on.
const CHECK: Duration = Duration::from_secs(30);

/// Whether a prompt's text is the one this sends.
pub(crate) fn is_prompt(text: &str) -> bool {
    text.trim() == PROMPT
}

/// The conversations seen limited with a known reset, by conversation key.
#[derive(Default)]
struct Waiting(HashMap<String, i64>);

impl Waiting {
    /// Takes in a `list_agents` listing at `now_ms`: the ids of the agents to
    /// prompt now, sorted. One stays waiting while limited, or idle since its reset
    /// within `grace_ms`; any other state, a question, or leaving the listing
    /// means someone moved it on, and it is not prompted.
    fn due(&mut self, agents: &[Value], now_ms: i64, grace_ms: i64) -> Vec<String> {
        let mut listed = HashMap::new();
        for agent in agents {
            let Some(key) = agent["conversation_key"]
                .as_str()
                .filter(|key| !key.is_empty())
            else {
                continue;
            };
            if agent["state"] == "limited"
                && let Some(at) = agent["limit_resets_ms"].as_i64()
            {
                self.0.insert(key.to_owned(), at);
            }
            listed.insert(key, agent);
        }
        let mut due = Vec::new();
        self.0.retain(|key, at| {
            let Some(agent) = listed.get(key.as_str()) else {
                return false;
            };
            if agent["state"] == "limited" {
                return true;
            }
            let reset = agent["state"] == "idle"
                && agent["detail"] == crate::agents::discovery::LIMIT_RESET
                && agent["question_pending"] != true;
            if !reset {
                return false;
            }
            if now_ms < at.saturating_add(grace_ms) {
                return true;
            }
            if let Some(id) = agent["id"].as_str() {
                due.push(id.to_owned());
            }
            false
        });
        due.sort();
        due
    }
}

/// Reads listings every `CHECK` while `[harnesses] resume_after_limit` is on,
/// and prompts each agent due.
/// `scans`: the worker's, whose newest listing a check reuses.
pub fn start(
    tmux_socket: PathBuf,
    scans: Option<crate::agents::handle::SharedScan>,
) -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("limit-resume".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Limit resume", Duration::from_secs(120));
            let every = vendetta_protocol::timer("LIMIT_RESUME_CHECK", CHECK);
            let grace = vendetta_protocol::timer("LIMIT_RESUME_GRACE", GRACE);
            let grace_ms = i64::try_from(grace.as_millis()).unwrap_or(i64::MAX);
            let mut control: Option<Box<dyn crate::agents::handle::Handle>> = None;
            let mut waiting = Waiting::default();
            let mut next = Instant::now();
            loop {
                heartbeat.beat();
                if Instant::now() < next {
                    std::thread::sleep(Duration::from_millis(250).min(every));
                    continue;
                }
                next = Instant::now() + every;
                if !crate::agents::harnesses::resume_after_limit() {
                    waiting = Waiting::default();
                    continue;
                }
                if control.is_none() {
                    control = crate::terminals::terminal::open(Some(tmux_socket.clone()))
                        .ok()
                        .map(|host| {
                            crate::agents::handle::open(
                                host,
                                crate::agents::handle::Open {
                                    local_only: true,
                                    scans: scans.clone(),
                                    ..Default::default()
                                },
                            )
                        });
                }
                let Some(control) = control.as_deref_mut() else {
                    continue;
                };
                let Ok(listing) = crate::agents::handle::read(control, |control| {
                    control.call("list_agents", serde_json::json!({}))
                }) else {
                    continue;
                };
                let agents = listing["agents"].as_array().cloned().unwrap_or_default();
                let now_ms = chrono::Utc::now().timestamp_millis();
                for id in waiting.due(&agents, now_ms, grace_ms) {
                    match control.send_as_worker(&id, PROMPT, NAME) {
                        Ok(sent) if sent["submitted"] == true => {}
                        Ok(sent) => eprintln!(
                            "Limit resume: {id} not prompted: {}",
                            vendetta_protocol::InputBlockReason::told(&sent).unwrap_or("refused")
                        ),
                        Err(error) => eprintln!("Limit resume: {id} not prompted: {error:#}"),
                    }
                }
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::discovery::LIMIT_RESET;
    use serde_json::json;

    fn agent(key: &str, state: &str, detail: &str, resets: Option<i64>) -> Value {
        let mut agent = json!({"id": format!("agent-{key}"), "conversation_key": key,
            "state": state, "detail": detail, "question_pending": false});
        if let Some(at) = resets {
            agent["limit_resets_ms"] = json!(at);
        }
        agent
    }

    #[test]
    fn an_agent_still_idle_on_its_reset_is_prompted_once_after_the_grace() {
        let mut waiting = Waiting::default();
        let limited = |key| {
            agent(
                key,
                "limited",
                "Usage limit reached · resets 17:50",
                Some(1_000),
            )
        };
        let reset = |key| agent(key, "idle", LIMIT_RESET, None);
        assert!(
            waiting
                .due(&[limited("a"), limited("b")], 500, 100)
                .is_empty()
        );
        // Reset, within the grace: waits.
        assert!(
            waiting
                .due(&[reset("a"), reset("b")], 1_050, 100)
                .is_empty()
        );
        // Past it: prompted, once.
        assert_eq!(
            waiting.due(&[reset("a"), reset("b")], 1_100, 100),
            ["agent-a", "agent-b"]
        );
        assert!(
            waiting
                .due(&[reset("a"), reset("b")], 2_000, 100)
                .is_empty()
        );
    }

    #[test]
    fn one_moved_on_gone_or_with_no_known_reset_is_never_prompted() {
        let mut waiting = Waiting::default();
        let limited = |key, at| agent(key, "limited", "Usage limit reached", at);
        waiting.due(
            &[
                limited("owner", Some(1_000)),
                limited("gone", Some(1_000)),
                limited("unknown", None),
                limited("asks", Some(1_000)),
            ],
            0,
            0,
        );
        let mut asks = agent("asks", "idle", LIMIT_RESET, None);
        asks["question_pending"] = json!(true);
        let after = [
            // The owner sent it something: it runs.
            agent("owner", "running", "Working", None),
            agent("unknown", "idle", LIMIT_RESET, None),
            asks,
        ];
        assert!(waiting.due(&after, 5_000, 0).is_empty());
        assert!(waiting.0.is_empty());
        assert!(is_prompt(&format!(" {PROMPT}\n")) && !is_prompt("Continue"));
    }
}
