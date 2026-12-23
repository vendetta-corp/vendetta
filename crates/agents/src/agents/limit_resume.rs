//! `[harnesses] resume_after_limit`: an agent whose turn ended on its
//! provider's usage limit is prompted, as the worker, to continue once that
//! limit has reset, once per limit, on its own watched thread.

use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Mutex,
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
pub fn is_prompt(text: &str) -> bool {
    text.trim() == PROMPT
}

vendetta_instance::instance_local! {
    /// The conversations whose resume is still to come, or going now.
    static DUE: Mutex<BTreeSet<String>> = const { Mutex::new(BTreeSet::new()) };
}

/// Whether `conversation` is still to be prompted to go on after a limit:
/// another prompt first would drop that one, and its work with it.
pub fn is_due(conversation: &str) -> bool {
    DUE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(conversation)
}

/// `waiting` still wait, and `sending` are prompted now.
fn set_due(waiting: &Waiting, sending: &[(String, String)]) {
    *DUE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = waiting
        .0
        .keys()
        .chain(sending.iter().map(|(key, _)| key))
        .cloned()
        .collect();
}

/// The conversations seen limited with a known reset, by conversation key.
#[derive(Default)]
struct Waiting(HashMap<String, i64>);

impl Waiting {
    /// Takes in a `list_agents` listing at `now_ms`: the agents to prompt now,
    /// each `(conversation, id)`, sorted. One stays waiting while limited, or idle since its reset
    /// within `grace_ms`; any other state, a question, or leaving the listing
    /// means someone moved it on, and it is not prompted.
    fn due(&mut self, agents: &[Value], now_ms: i64, grace_ms: i64) -> Vec<(String, String)> {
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
                due.push((key.clone(), id.to_owned()));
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
                    set_due(&waiting, &[]);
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
                let mut agents = listing["agents"].as_array().cloned().unwrap_or_default();
                // A group's stopped turn is not gone on with.
                let groups = crate::agents::group_members::current();
                agents.retain(|agent| {
                    let conversation = agent["conversation_key"].as_str();
                    !conversation.is_some_and(|key| groups.stopped(key))
                });
                let now_ms = chrono::Utc::now().timestamp_millis();
                let due = waiting.due(&agents, now_ms, grace_ms);
                set_due(&waiting, &due);
                for (_, id) in &due {
                    match control.send_as_worker(id, PROMPT, NAME) {
                        Ok(sent) if sent["submitted"] == true => {}
                        Ok(sent) => eprintln!(
                            "Limit resume: {id} not prompted: {}",
                            vendetta_protocol::InputBlockReason::told(&sent).unwrap_or("refused")
                        ),
                        Err(error) => eprintln!("Limit resume: {id} not prompted: {error:#}"),
                    }
                }
                set_due(&waiting, &[]);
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
        set_due(&waiting, &[]);
        assert!(is_due("a") && is_due("b"));
        // Past it: prompted, once.
        let due = waiting.due(&[reset("a"), reset("b")], 1_100, 100);
        assert_eq!(
            due,
            [
                ("a".to_owned(), "agent-a".to_owned()),
                ("b".to_owned(), "agent-b".to_owned())
            ]
        );
        // Theirs until they are prompted: no other prompt goes first.
        set_due(&waiting, &due);
        assert!(is_due("a") && is_due("b"));
        set_due(&waiting, &[]);
        assert!(!is_due("a"));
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
