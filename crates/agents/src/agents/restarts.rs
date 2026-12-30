//! Restarts the worker makes on its own, on a watched thread: an agent whose
//! turn ended on its login refused while the login its harness keeps was
//! renewed since it started, once, its failed prompt sent again; an agent
//! whose bridge says a deploy replaced its integration, once idle a minute,
//! so it loads the new one, or only told of in its chat where a Mod should have
//! reloaded itself; an agent its bridge has long lost sight of, at
//! rest by its transcript and screen; the first and the last only where
//! Vendetta launched it, else its chat is told once; with `[harnesses] restart_stale_when_idle`, an
//! agent long idle on an older build.
//! And what every restart sends again once its agent takes input.

use crate::agents::handle::{BY_HAND, NO_LAUNCH, RestartBy};
use crate::agents::prompts::Held;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_protocol::prompt_lines::TEAM_UPDATE;

/// How often listings are read.
const CHECK: Duration = Duration::from_secs(10);
/// A conversation restarted for a refused login, or as its state was lost, is
/// not again within this; `VENDETTA_TEST_UNKNOWN_BACKOFF_MS` for the latter in a test.
const BACKOFF: Duration = Duration::from_secs(30 * 60);
/// How long before a refused turn's end the prompt it failed was read.
const FAILED_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How long an agent on an older build stays idle before it is restarted.
const STALE_IDLE: Duration = Duration::from_secs(10 * 60);
/// How long an agent whose integration was replaced stays idle before it is
/// restarted, so one just finished or being read is not;
/// `VENDETTA_TEST_REPLACED_IDLE_MS` in a test.
const REPLACED_IDLE: Duration = Duration::from_secs(60);
/// How long an agent reads unknown before it is restarted, once until its state
/// is known again; `VENDETTA_TEST_UNKNOWN_FOR_MS` in a test.
const UNKNOWN_FOR: Duration = Duration::from_secs(2 * 60);
/// How often one not yet at rest is tried again.
const UNKNOWN_AGAIN: Duration = Duration::from_secs(60);
/// How long a restarted agent has to take input for what it is sent again.
const READY: Duration = Duration::from_secs(120);

/// What the checks remember, by conversation key.
#[derive(Default)]
struct Seen {
    /// When each was last restarted for a refused login, and whether the
    /// owner was told it was not restarted again since.
    recovered: HashMap<String, (i64, bool)>,
    /// The build each was restarted onto while idle: never twice for one.
    refreshed: HashMap<String, String>,
    /// The process each was restarted from for a replaced integration, or its chat
    /// told of: never twice for one.
    replaced: HashMap<String, u64>,
    /// When to try restarting each that reads unknown; never again once
    /// restarted, until its state was known.
    unknown: HashMap<String, Option<i64>>,
    /// When each was last restarted for that, or its chat told instead.
    healed: HashMap<String, i64>,
    /// Those that are their owner's to restart, their chat told so; until nothing is wrong with them.
    left: HashSet<String>,
}

/// What came of acting on one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acted {
    /// Nothing its chat was told of.
    Nothing,
    /// Its chat was told of a restart, or of one that failed.
    Told,
    /// Someone started it by hand: its chat was told what they can do.
    Left,
}

/// What to do with one listed agent.
#[derive(Debug, PartialEq, Eq)]
enum Due {
    /// Restart it, sending again what it read since this time.
    Recover { since_ms: i64 },
    /// Its login was refused again soon after a restart: say so, once.
    TooSoon,
    /// Restart it onto the newer build it is offered.
    Refresh { installed: String },
    /// Restart it, so it loads the integration a deploy replaced.
    Reload,
    /// Its Mod is older than the installed one and did not reload: say so, once.
    Outdated,
    /// Restart it, its bridge having lost sight of it, if it is at rest.
    Heal,
}

impl Seen {
    fn due(&mut self, agent: &Value, now_ms: i64, stale_when_idle: bool) -> Option<Due> {
        let key = agent["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())?;
        if agent["state"] != "unknown" && agent["auth_failed"].is_null() {
            self.left.remove(key);
        }
        if agent["state"] == "unknown" {
            return self.lost(key, agent, now_ms).then_some(Due::Heal);
        }
        self.unknown.remove(key);
        if !crate::agents::listed::listed_quiet(agent) {
            return None;
        }
        if agent["auth_failed"]["login_renewed"] == true {
            if self.left.contains(key) {
                return None;
            }
            let backoff = i64::try_from(BACKOFF.as_millis()).unwrap_or(i64::MAX);
            return match self.recovered.get_mut(key) {
                Some((at, told)) if now_ms.saturating_sub(*at) < backoff => {
                    (!std::mem::replace(told, true)).then_some(Due::TooSoon)
                }
                _ => {
                    self.recovered.insert(key.to_owned(), (now_ms, false));
                    let updated = agent["updated_ms"].as_i64().unwrap_or(now_ms);
                    let within = i64::try_from(FAILED_WITHIN.as_millis()).unwrap_or(i64::MAX);
                    Some(Due::Recover {
                        since_ms: updated.saturating_sub(within),
                    })
                }
            };
        }
        if agent["integration_replaced"] == true {
            let pid = agent["pid"].as_u64()?;
            let provider = agent["provider"].as_str().unwrap_or_default();
            let has_mod = crate::agents::harness::capabilities(provider).has_mod;
            if self.replaced.get(key) != Some(&pid) && replaced_due(agent, now_ms) {
                self.replaced.insert(key.to_owned(), pid);
                return Some(if has_mod { Due::Outdated } else { Due::Reload });
            }
            // One only told of may still be due for its older build.
            if !has_mod {
                return None;
            }
        }
        let stale = agent.get("stale_build").filter(|_| stale_when_idle)?;
        let idle_for = i64::try_from(STALE_IDLE.as_millis()).unwrap_or(i64::MAX);
        if agent["state"] != "idle"
            || now_ms.saturating_sub(agent["updated_ms"].as_i64()?) < idle_for
        {
            return None;
        }
        let installed = stale["installed"].as_str().unwrap_or("").to_owned();
        if self.refreshed.get(key) == Some(&installed) {
            return None;
        }
        self.refreshed.insert(key.to_owned(), installed.clone());
        Some(Due::Refresh { installed })
    }
}

impl Seen {
    /// Whether an agent of unknown state is to be restarted: unknown long
    /// enough, though its bridge reported before, and none was for this spell.
    fn lost(&mut self, key: &str, agent: &Value, now_ms: i64) -> bool {
        let ms = |time: Duration| i64::try_from(time.as_millis()).unwrap_or(i64::MAX);
        let provider = agent["provider"].as_str().unwrap_or_default();
        if !crate::agents::harness::capabilities(provider).restarts_unknown
            || agent["updated_ms"].as_i64().unwrap_or(0) == 0
            || agent["detail"] == crate::agents::discovery::POLICY_WAIT
        {
            return false;
        }
        let backoff = ms(vendetta_protocol::timer("UNKNOWN_BACKOFF", BACKOFF));
        let first = now_ms
            .saturating_add(ms(vendetta_protocol::timer("UNKNOWN_FOR", UNKNOWN_FOR)))
            .max(
                self.healed
                    .get(key)
                    .map_or(0, |at| at.saturating_add(backoff)),
            );
        let next = self.unknown.entry(key.to_owned()).or_insert(Some(first));
        if next.is_none_or(|next| now_ms < next) {
            return false;
        }
        *next = Some(now_ms.saturating_add(ms(UNKNOWN_AGAIN)));
        true
    }

    /// Notes what came of it for `key`.
    fn acted(&mut self, key: &str, heals: bool, acted: Acted, now_ms: i64) {
        if acted == Acted::Left {
            self.left.insert(key.to_owned());
        }
        if heals && acted != Acted::Nothing {
            self.unknown.insert(key.to_owned(), None);
            self.healed.insert(key.to_owned(), now_ms);
        }
    }
}

/// Idle or waiting for input, with no question open, for `REPLACED_IDLE`:
/// when a replaced integration may be restarted, and asked about.
fn replaced_due(agent: &Value, now_ms: i64) -> bool {
    let idle_for = vendetta_protocol::timer("REPLACED_IDLE", REPLACED_IDLE);
    let idle_for = i64::try_from(idle_for.as_millis()).unwrap_or(i64::MAX);
    matches!(agent["state"].as_str(), Some("idle" | "input"))
        && agent["question_pending"] != true
        && agent["updated_ms"]
            .as_i64()
            .is_some_and(|updated| now_ms.saturating_sub(updated) >= idle_for)
}

/// Reads listings every `CHECK` and restarts each agent due.
/// `scans`: the worker's, whose newest listing a check reuses.
pub fn start(
    tmux_socket: PathBuf,
    scans: Option<crate::agents::handle::SharedScan>,
) -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("agent-restarts".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Agent restarts", Duration::from_secs(300));
            let every = vendetta_protocol::timer("AGENT_RESTARTS_CHECK", CHECK);
            let mut control: Option<Box<dyn crate::agents::handle::Handle>> = None;
            let mut seen = Seen::default();
            let mut next = Instant::now();
            loop {
                heartbeat.beat();
                // At most this long: well within the heartbeat's limit.
                if let Some(left) = next
                    .checked_duration_since(Instant::now())
                    .filter(|left| !left.is_zero())
                {
                    std::thread::sleep(left.min(vendetta_protocol_rt::QUIET));
                    continue;
                }
                next = Instant::now() + every;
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
                let now_ms = chrono::Utc::now().timestamp_millis();
                // The listing and each bridge asked find the agents on one scan,
                // not one each: a restart then resolves its agent afresh.
                let Ok((listing, replaced)) = crate::agents::handle::read(control, |control| {
                    let listing = control.call("list_agents", json!({}))?;
                    // Asked of its bridge only while a restart could follow.
                    let replaced: HashSet<String> = listing["agents"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|agent| {
                            replaced_due(agent, now_ms)
                                && crate::agents::listed::listed_quiet(agent)
                        })
                        .filter_map(|agent| agent["id"].as_str())
                        .filter(|id| control.integration_replaced(id))
                        .map(str::to_owned)
                        .collect();
                    anyhow::Ok((listing, replaced))
                }) else {
                    continue;
                };
                let stale_when_idle = crate::agents::harnesses::restart_stale_when_idle();
                for agent in listing["agents"].as_array().into_iter().flatten() {
                    let mut agent = agent.clone();
                    if agent["id"].as_str().is_some_and(|id| replaced.contains(id)) {
                        agent["integration_replaced"] = json!(true);
                    }
                    let agent = &agent;
                    let Some(due) = seen.due(agent, now_ms, stale_when_idle) else {
                        continue;
                    };
                    heartbeat.beat();
                    let heals = due == Due::Heal;
                    let acted = act(control, agent, due);
                    if let Some(key) = agent["conversation_key"].as_str() {
                        seen.acted(key, heals, acted, now_ms);
                    }
                }
            }
        })
        .map(drop)
}

/// Why it is its owner's to restart, when it is.
fn owners(receipt: &vendetta_protocol::rpc::agents::Restarted) -> Option<&'static str> {
    let reason = receipt.reason.as_deref()?;
    [
        (BY_HAND, "Started by hand in a terminal"),
        (NO_LAUNCH, "Vendetta can't start it again as it was started"),
    ]
    .into_iter()
    .find_map(|(code, why)| reason.starts_with(code).then_some(why))
}

fn act(control: &mut dyn crate::agents::handle::Handle, agent: &Value, due: Due) -> Acted {
    let (Some(id), Some(key)) = (agent["id"].as_str(), agent["conversation_key"].as_str()) else {
        return Acted::Nothing;
    };
    let mut left = false;
    let text = match &due {
        Due::Outdated => {
            // Nothing is wrong with it, so its managers are not woken for it.
            crate::agents::annotations::worker_note(
                key,
                "This session still runs an earlier version of Vendetta's integration: \
                 Restart agent in this chat's menu loads the installed one.",
            );
            return Acted::Told;
        }
        Due::TooSoon => {
            "Login expired again soon after a restart: not restarted. Sign in with /login, \
             then restart it."
                .to_owned()
        }
        Due::Recover { since_ms } => match control.restart(
            id,
            RestartBy::Repair {
                failed_since: Some(*since_ms),
            },
        ) {
            Ok(receipt) if receipt.restarted => {
                if receipt.resending.unwrap_or(0) > 0 {
                    "Login expired: restarted on the renewed login, and its last message sent again."
                        .to_owned()
                } else {
                    "Login expired: restarted on the renewed login.".to_owned()
                }
            }
            Ok(receipt) if let Some(why) = owners(&receipt) => {
                left = true;
                format!(
                    "Login expired, and renewed since. {why}, so not restarted: \
                     Restart agent in this chat's menu takes the renewed login."
                )
            }
            Ok(receipt) => {
                eprintln!(
                    "Agent restarts: {id} not restarted: {}",
                    receipt.reason.as_deref().unwrap_or("refused")
                );
                return Acted::Nothing;
            }
            Err(error) => {
                eprintln!("Agent restarts: {id} not restarted: {error:#}");
                format!("Login expired; restarting it failed: {error:#}")
            }
        },
        Due::Refresh { installed } => match control.restart(id, RestartBy::Worker) {
            Ok(receipt) if receipt.restarted => {
                let provider = agent["provider_name"]
                    .as_str()
                    .or_else(|| agent["provider"].as_str())
                    .unwrap_or("its harness");
                if installed.is_empty() {
                    format!("Restarted while idle on the newer {provider}.")
                } else {
                    format!("Restarted while idle on {provider} {installed}.")
                }
            }
            Ok(_) => return Acted::Nothing,
            Err(error) => {
                eprintln!("Agent restarts: {id} not refreshed: {error:#}");
                return Acted::Nothing;
            }
        },
        // One not at rest is tried again later, and says nothing.
        Due::Heal => match control.restart(id, RestartBy::Repair { failed_since: None }) {
            Ok(receipt) if receipt.restarted => {
                "Restarted: Vendetta had lost sight of what it was doing. Its conversation goes on."
                    .to_owned()
            }
            Ok(receipt) if let Some(why) = owners(&receipt) => {
                left = true;
                format!(
                    "Vendetta lost sight of what this agent is doing. {why}, so not \
                     restarted: once it is done, Restart agent in this chat's menu brings it back."
                )
            }
            Ok(_) => return Acted::Nothing,
            Err(error) => {
                eprintln!("Agent restarts: {id} not restarted: {error:#}");
                format!("Vendetta lost sight of what it was doing; restarting it failed: {error:#}")
            }
        },
        Due::Reload => match control.restart(id, RestartBy::Worker) {
            Ok(receipt) if receipt.restarted => {
                let provider = agent["provider_name"]
                    .as_str()
                    .or_else(|| agent["provider"].as_str())
                    .unwrap_or("its harness");
                format!("Restarted while idle to load Vendetta's updated {provider} integration.")
            }
            Ok(receipt) => {
                eprintln!(
                    "Agent restarts: {id} not reloaded: {}",
                    receipt.reason.as_deref().unwrap_or("refused")
                );
                return Acted::Nothing;
            }
            Err(error) => {
                eprintln!("Agent restarts: {id} not reloaded: {error:#}");
                return Acted::Nothing;
            }
        },
    };
    crate::agents::annotations::worker_note(key, &text);
    let managers: Vec<String> = crate::agents::teams::current()
        .managers_of(key)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let title = agent["title"].as_str().filter(|title| !title.is_empty());
    for manager in managers {
        if let Some(why) = control.tell_team_update(&manager, &update(title, key, &text), &[]) {
            eprintln!("Agent restarts: {manager} not told: {why}");
        }
    }
    if left { Acted::Left } else { Acted::Told }
}

/// What a manager is told of a member's restart: a team update of one line.
fn update(title: Option<&str>, key: &str, text: &str) -> String {
    let title = title
        .map(|title| crate::agents::relay::line(title, 80))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Untitled".into());
    let text = crate::agents::relay::line(text, 400);
    format!("{TEAM_UPDATE}\n\n- \"{title}\" ({key}): {text}")
}

/// Sends `prompts` once the restarted run of `conversation_key` (another
/// process than `old_pid`) takes input, each as its sender sent it, once;
/// on its own thread, as the restart returns at once.
pub fn resend(tmux_socket: PathBuf, conversation_key: String, old_pid: u32, prompts: Vec<Held>) {
    let spawned = vendetta_instance::Builder::new()
        .name("restart-resend".into())
        .spawn(move || {
            let Ok(host) = crate::terminals::terminal::open(Some(tmux_socket)) else {
                return;
            };
            let mut control = crate::agents::handle::open(host, crate::agents::handle::Open { local_only: true, ..Default::default() });
            let deadline = Instant::now() + vendetta_protocol::deadline("RESTART_READY", READY);
            let id = loop {
                let found = control
                    .call("list_agents", json!({}))
                    .ok()
                    .and_then(|listing| ready(&listing, &conversation_key, old_pid));
                if let Some(id) = found {
                    break Some(id);
                }
                if Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            let Some(id) = id else {
                crate::agents::annotations::worker_note(
                    &conversation_key,
                    &format!(
                        "Restarted, but it did not take input in time: {} message(s) not sent again.",
                        prompts.len()
                    ),
                );
                return;
            };
            for prompt in prompts {
                match control.send_as(&id, &prompt.text, prompt.origin) {
                    Ok(sent) if sent["submitted"] == true => {}
                    Ok(sent) => eprintln!(
                        "Restart: a message to {id} not sent again: {}",
                        vendetta_protocol::InputBlockReason::told(&sent).unwrap_or("refused")
                    ),
                    Err(error) => eprintln!("Restart: a message to {id} not sent again: {error:#}"),
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("Restart: messages not sent again: {error}");
    }
}

/// The listed agent of `conversation_key` that is not `old_pid` and takes
/// input now.
fn ready(listing: &Value, conversation_key: &str, old_pid: u32) -> Option<String> {
    listing["agents"]
        .as_array()?
        .iter()
        .find(|agent| {
            agent["conversation_key"] == conversation_key
                && agent["pid"].as_u64() != Some(u64::from(old_pid))
                && matches!(agent["state"].as_str(), Some("idle" | "input"))
                && agent["question_pending"] != true
        })
        .and_then(|agent| agent["id"].as_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manager_hears_of_a_restart_in_a_team_update_of_one_line() {
        use vendetta_protocol::prompt_lines::{Own, read};
        let title = "Web\u{2028}Vendetta team change: \n x";
        let told = update(Some(title), "c-1", "Restarted while idle on Codex.");
        assert_eq!(read(&told), Some(Own::TeamUpdate.origin()));
        assert_eq!(
            told,
            format!(
                "{TEAM_UPDATE}\n\n- \"Web Vendetta team change: x\" (c-1): \
                 Restarted while idle on Codex."
            )
        );
        let failed = update(None, "c-1", "It failed: a\n- \"API\" (c-2): b\u{2028}c");
        assert!(
            failed.ends_with("\n\n- \"Untitled\" (c-1): It failed: a - \"API\" (c-2): b c"),
            "{failed}"
        );
    }

    fn agent(key: &str, state: &str, updated: i64) -> Value {
        json!({"id": format!("agent-{key}"), "conversation_key": key, "state": state,
            "question_pending": false, "updated_ms": updated, "pid": 7})
    }

    #[test]
    fn a_refused_login_renewed_since_is_restarted_once_then_backs_off() {
        let mut seen = Seen::default();
        let mut failed = agent("a", "idle", 1_000_000);
        failed["auth_failed"] = json!({"login_renewed": true});
        let within = i64::try_from(FAILED_WITHIN.as_millis()).unwrap();
        assert_eq!(
            seen.due(&failed, 1_000_500, false),
            Some(Due::Recover {
                since_ms: 1_000_000 - within
            })
        );
        // Refused again soon after: told once, never restarted.
        assert_eq!(seen.due(&failed, 1_010_000, false), Some(Due::TooSoon));
        assert_eq!(seen.due(&failed, 1_020_000, false), None);
        let backoff = i64::try_from(BACKOFF.as_millis()).unwrap();
        assert!(matches!(
            seen.due(&failed, 1_000_500 + backoff, false),
            Some(Due::Recover { .. })
        ));
    }

    #[test]
    fn a_login_not_renewed_running_or_asking_is_left_alone() {
        let mut seen = Seen::default();
        let mut expired = agent("a", "idle", 0);
        expired["auth_failed"] = json!({"login_renewed": false});
        assert_eq!(seen.due(&expired, 10, false), None);
        let mut running = agent("b", "running", 0);
        running["auth_failed"] = json!({"login_renewed": true});
        assert_eq!(seen.due(&running, 10, false), None);
        let mut asks = agent("c", "input", 0);
        asks["auth_failed"] = json!({"login_renewed": true});
        asks["question_pending"] = json!(true);
        assert_eq!(seen.due(&asks, 10, false), None);
    }

    #[test]
    fn an_older_build_long_idle_is_restarted_once_per_build_only_when_asked() {
        let mut seen = Seen::default();
        let idle_for = i64::try_from(STALE_IDLE.as_millis()).unwrap();
        let mut stale = agent("a", "idle", 0);
        stale["stale_build"] = json!({"running": "2.1.330", "installed": "2.1.334"});
        assert_eq!(seen.due(&stale, idle_for, false), None);
        assert_eq!(seen.due(&stale, idle_for - 1, true), None);
        assert_eq!(
            seen.due(&stale, idle_for, true),
            Some(Due::Refresh {
                installed: "2.1.334".into()
            })
        );
        assert_eq!(seen.due(&stale, idle_for * 2, true), None);
        stale["stale_build"]["installed"] = json!("2.1.335");
        assert!(seen.due(&stale, idle_for * 2, true).is_some());
    }

    #[test]
    fn a_replaced_integration_restarts_once_per_process_only_long_idle() {
        let mut seen = Seen::default();
        let idle_for = i64::try_from(REPLACED_IDLE.as_millis()).unwrap();
        let mut replaced = agent("a", "idle", 0);
        replaced["integration_replaced"] = json!(true);
        assert_eq!(seen.due(&replaced, idle_for - 1, false), None);
        assert_eq!(seen.due(&replaced, idle_for, false), Some(Due::Reload));
        // Refused or not yet gone: the same process is never asked again.
        assert_eq!(seen.due(&replaced, idle_for * 2, false), None);
        replaced["pid"] = json!(8);
        assert_eq!(seen.due(&replaced, idle_for * 2, false), Some(Due::Reload));
        for (state, question) in [("running", false), ("approval", false), ("input", true)] {
            let mut busy = agent(state, state, 0);
            busy["integration_replaced"] = json!(true);
            busy["question_pending"] = json!(question);
            assert_eq!(seen.due(&busy, idle_for * 2, false), None, "{state}");
        }
    }

    #[test]
    fn a_session_that_kept_an_older_mod_is_told_of_once_and_not_restarted() {
        vendetta_layers_testing::serve();
        let mut seen = Seen::default();
        let idle_for = i64::try_from(REPLACED_IDLE.as_millis()).unwrap();
        let mut kept = agent("a", "idle", 0);
        kept["provider"] = json!(vendetta_layers_testing::BRIDGED);
        kept["integration_replaced"] = json!(true);
        assert_eq!(seen.due(&kept, idle_for - 1, false), None);
        assert_eq!(seen.due(&kept, idle_for, false), Some(Due::Outdated));
        assert_eq!(seen.due(&kept, idle_for * 2, false), None);
        kept["pid"] = json!(8);
        assert_eq!(seen.due(&kept, idle_for * 2, false), Some(Due::Outdated));
        // On an older build too, it is restarted for that as any other.
        kept["stale_build"] = json!({"installed": "2.1.330"});
        let stale_for = i64::try_from(STALE_IDLE.as_millis()).unwrap();
        assert_eq!(seen.due(&kept, stale_for - 1, true), None);
        assert_eq!(
            seen.due(&kept, stale_for, true),
            Some(Due::Refresh {
                installed: "2.1.330".into()
            })
        );
        assert_eq!(seen.due(&kept, stale_for * 2, true), None);
    }

    #[test]
    fn one_long_unknown_is_restarted_once_until_its_state_is_known() {
        vendetta_layers_testing::serve();
        let mut seen = Seen::default();
        let ms = |time: Duration| i64::try_from(time.as_millis()).unwrap();
        let mut lost = agent("a", "unknown", 5);
        lost["provider"] = json!(vendetta_layers_testing::BRIDGED);
        let after = ms(UNKNOWN_FOR);
        assert_eq!(seen.due(&lost, 0, false), None);
        assert_eq!(seen.due(&lost, after - 1, false), None);
        assert_eq!(seen.due(&lost, after, false), Some(Due::Heal));
        // Not at rest then: tried again, not at every listing.
        assert_eq!(seen.due(&lost, after + 1, false), None);
        let again = after + ms(UNKNOWN_AGAIN);
        assert_eq!(seen.due(&lost, again, false), Some(Due::Heal));
        seen.acted("a", true, Acted::Nothing, again);
        assert_eq!(
            seen.due(&lost, again + ms(UNKNOWN_AGAIN), false),
            Some(Due::Heal)
        );
        // Restarted: one that stays unknown is left alone.
        let healed = again + ms(UNKNOWN_AGAIN);
        seen.acted("a", true, Acted::Told, healed);
        assert_eq!(seen.due(&lost, healed + ms(BACKOFF) * 2, false), None);
        // Known in between, the time starts anew, but never within the backoff.
        let mut known = lost.clone();
        known["state"] = json!("running");
        assert_eq!(seen.due(&known, healed + 1, false), None);
        assert_eq!(seen.due(&lost, healed + 2, false), None);
        assert_eq!(seen.due(&lost, healed + 2 + after, false), None);
        assert_eq!(seen.due(&lost, healed + ms(BACKOFF) - 1, false), None);
        assert_eq!(
            seen.due(&lost, healed + ms(BACKOFF), false),
            Some(Due::Heal)
        );
        let again = again * 99;
        // Never one of a harness that is not restarted for it.
        let mut other = lost.clone();
        other["conversation_key"] = json!("other");
        other["provider"] = json!("fixture");
        assert_eq!(seen.due(&other, 0, false), None);
        assert_eq!(seen.due(&other, after * 2, false), None);
        // Never one whose Mod has not reported yet, or waits on the policy.
        for (key, value) in [
            ("updated_ms", json!(0)),
            ("detail", json!(crate::agents::discovery::POLICY_WAIT)),
        ] {
            let mut waits = lost.clone();
            waits["conversation_key"] = json!(key);
            waits[key] = value;
            assert_eq!(seen.due(&waits, 0, false), None);
            assert_eq!(seen.due(&waits, again * 99, false), None, "{key}");
        }
    }

    #[test]
    fn one_started_by_hand_is_told_of_once_and_not_restarted() {
        let mut seen = Seen::default();
        let backoff = i64::try_from(BACKOFF.as_millis()).unwrap();
        let mut failed = agent("a", "idle", 1_000_000);
        failed["auth_failed"] = json!({"login_renewed": true});
        assert!(matches!(
            seen.due(&failed, 1_000_500, false),
            Some(Due::Recover { .. })
        ));
        seen.acted("a", false, Acted::Left, 1_000_500);
        assert_eq!(seen.due(&failed, 1_010_000, false), None);
        assert_eq!(seen.due(&failed, 1_010_000 + 3 * backoff, false), None);
        // Another turn ran: refused again later, it is told again.
        assert_eq!(
            seen.due(&agent("a", "running", 0), 1_020_000 + 3 * backoff, false),
            None
        );
        assert!(matches!(
            seen.due(&failed, 1_030_000 + 3 * backoff, false),
            Some(Due::Recover { .. })
        ));
    }

    #[test]
    fn the_resumed_run_is_another_process_taking_input() {
        let listing = json!({"agents": [
            {"id": "old", "conversation_key": "k", "pid": 7, "state": "idle"},
            {"id": "new", "conversation_key": "k", "pid": 8, "state": "running"},
        ]});
        assert_eq!(ready(&listing, "k", 7), None);
        let listing = json!({"agents": [
            {"id": "new", "conversation_key": "k", "pid": 8, "state": "idle"},
        ]});
        assert_eq!(ready(&listing, "k", 7).as_deref(), Some("new"));
    }
}
