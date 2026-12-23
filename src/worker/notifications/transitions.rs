//! Agent state transition tracking, `running.json` restart persistence,
//! and held alerts awaiting UI display (`Awaiting`).

use super::router::{Message, SandboxBudget, held_by, muted_there, process_gone, shown_project};
use super::told::Told;
use super::{HOLD, REPEAT, SHOWN_WAIT};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_agents::agents::history::{Activity, Entry};
/// The state transitions give an agent running only for the background work its
/// ended turn left.
const BACKGROUND: &str = "background";
/// How far apart a hook and a listing may date one failure.
const SAME_FAILURE: Duration = Duration::from_secs(2);

/// The processes the last listing saw at work, kept so a worker that restarts,
/// as a deploy does, tells of what ended while it was down.
pub(super) const RUNNING_FILE: &str = "running.json";
/// How often the kept list is rewritten while unchanged, proving it current.
pub(super) const RUNNING_REFRESH: Duration = Duration::from_secs(60);
/// How old a kept list a starting worker still takes.
pub(super) const RUNNING_FRESH_MS: i64 = 5 * 60_000;
/// How long before it kept its list the last worker may have read the history.
pub(super) const LAST_READ_MS: i64 = 5_000;
/// The most processes at work kept, within the state file's bound.
pub(super) const RUNNING_KEPT: usize = 256;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Running {
    pub(super) saved_ms: i64,
    /// Each with the conversation it runs, as [`held_by`] names it.
    pub(super) processes: Turns,
}

/// The processes whose turn, or what it left in the background, runs: each
/// one's state and conversation, as [`Shown`] has them.
pub(super) type Turns = BTreeMap<String, (String, String)>;

impl Running {
    /// Whether a worker starting at `now_ms` goes on from it.
    pub(super) fn fresh(&self, now_ms: i64) -> bool {
        (0..RUNNING_FRESH_MS).contains(&now_ms.saturating_sub(self.saved_ms))
    }
}

/// The process key of the process that journaled `entry`.
pub(super) fn process_of(entry: &Entry) -> String {
    vendetta_protocol::process_key(
        &entry.boot,
        &entry.provider,
        entry.pid,
        &entry.process_start,
    )
}

/// An agent as a listing showed it.
#[derive(Clone, Default)]
pub(super) struct Shown {
    state: String,
    question: bool,
    /// Its conversation, as [`held_by`] names it; empty for one no listing
    /// showed yet.
    chat: String,
}

/// The previous state of an agent no listing showed yet.
static UNSEEN: Shown = Shown {
    state: String::new(),
    question: false,
    chat: String::new(),
};

/// Alerts from observed agent state, for harnesses whose turns record no hook
/// activity. A hook alert for the same conversation wins.
#[derive(Default)]
pub(super) struct Transitions {
    /// The previous listing's agents, by process.
    pub(super) states: Option<HashMap<String, Shown>>,
    /// When the first listing was taken: an agent a later listing shows first,
    /// with a state written since, changed into it then.
    pub(super) baseline_ms: i64,
    /// When each running process's current turn started, from `turn_started_ms`
    /// or the first poll that saw it running.
    pub(super) started: HashMap<String, i64>,
    /// The previous listing's agents, as an exit reports them, by process.
    pub(super) listed: HashMap<String, Observed>,
    /// Agents whose process ended since the last call to `exits`.
    pub(super) exited: Vec<Observed>,
    /// The turn each process last ended on an error, as a listing showed it.
    pub(super) failed: HashMap<String, String>,
    /// When the newest approval each process waits on opened, as a listing showed it.
    pub(super) opened: HashMap<String, i64>,
    /// What a test says discovery knows, its processes being names alone.
    #[cfg(test)]
    pub(super) failed_now: HashMap<String, (String, i64)>,
    #[cfg(test)]
    pub(super) events_now: HashMap<String, Option<Vec<String>>>,
    #[cfg(test)]
    pub(super) opened_now: HashMap<String, i64>,
    pub(super) pending: Vec<(Instant, Observed)>,
    /// The latest alert by app link hash: when it was processed, and when
    /// its event happened (0 when unknown).
    pub(super) recent: HashMap<String, (Instant, i64)>,
    /// Quiet turns' ends an event told, as `recent` keeps alerts: they hold
    /// back only a listing's showing of that same end.
    pub(super) quiet_ended: HashMap<String, (Instant, i64)>,
}

#[derive(Clone)]
pub(super) struct Observed {
    pub(super) process: String,
    pub(super) provider: String,
    pub(super) session: String,
    pub(super) project: String,
    /// It is the Master.
    pub(super) master: bool,
    pub(super) activity: Activity,
    pub(super) title: String,
    pub(super) key: String,
    /// What it asks or reports, as the listing says.
    pub(super) detail: String,
    /// The tmux pane it shows in; empty outside tmux.
    pub(super) pane: String,
    /// The listing's time, which the app reports once it shows it.
    pub(super) updated_ms: i64,
    pub(super) turn_started_ms: Option<i64>,
    /// The harness's own ids of it, each told once.
    pub(super) events: Vec<String>,
    /// A manager's turn a team update started, which alerts nobody.
    pub(super) quiet: bool,
    /// A finished turn's background work still running.
    pub(super) background: usize,
    /// A sandbox's agent its sandbox mutes, as the listing says (#262).
    pub(super) muted: bool,
}

/// Due alerts held until a plugin that shows agents' replies, the app, shows
/// their chat as listed when they fired, or [`SHOWN_WAIT`] passes.
#[derive(Default)]
pub(super) struct Awaiting {
    pub(super) held: Vec<Held>,
    /// What sandboxes' agents may still alert the owner of.
    pub(super) budget: SandboxBudget,
    pub(super) told: Told,
    /// Quiet turns whose end an event told, by chat and when it happened,
    /// for [`Transitions`] to take: a listing showing the same end later is
    /// no alert either, whatever its own quiet mark says by then.
    pub(super) quiet_ended: Vec<(String, i64)>,
}

pub(super) struct Held {
    pub(super) until: Instant,
    pub(super) key: String,
    pub(super) updated_ms: i64,
    pub(super) message: Arc<Message>,
    pub(super) deadline: Instant,
    /// Its entry in the worker's notifications, which plugins push once due.
    pub(super) notice: Option<u64>,
}

/// A due alert: its message, until when it is worth sending, and its entry
/// in the worker's notifications.
pub(super) type Released = (Arc<Message>, Instant, Option<u64>);

impl Awaiting {
    pub(super) fn hold(
        &mut self,
        (key, updated_ms): (String, i64),
        message: Arc<Message>,
        deadline: Instant,
        notice: Option<u64>,
        now: Instant,
    ) {
        self.held.push(Held {
            until: now + SHOWN_WAIT,
            key,
            updated_ms,
            message,
            deadline,
            notice,
        });
    }

    /// The alerts to send now, with their deadlines: shown, out of time, or
    /// with no plugin to wait for (`shown` answers none).
    pub(super) fn released(
        &mut self,
        now: Instant,
        shown: impl Fn(&str, i64) -> Option<bool>,
    ) -> Vec<Released> {
        let mut released = Vec::new();
        self.held.retain(|held| {
            let ready = now >= held.until || shown(&held.key, held.updated_ms) != Some(false);
            if ready {
                released.push((held.message.clone(), held.deadline, held.notice));
            }
            !ready
        });
        released
    }
}

impl Transitions {
    /// A starting worker's: the agents its predecessor saw at work, when it
    /// kept them recently, are its first listing's previous state; otherwise
    /// that listing is a baseline.
    pub(super) fn resumed(kept: Option<Running>, now_ms: i64) -> Self {
        let running = |(process, (state, chat))| {
            let question = false;
            (
                process,
                Shown {
                    state,
                    question,
                    chat,
                },
            )
        };
        let states = kept
            .filter(|kept| kept.fresh(now_ms))
            .map(|kept| kept.processes.into_iter().map(running).collect());
        Self {
            baseline_ms: if states.is_some() { now_ms } else { 0 },
            states,
            ..Self::default()
        }
    }

    /// The agent last listed with the conversation `key`: `process` where that
    /// shows it, else one that does, else `process` with another.
    pub(super) fn showing(&self, process: &str, key: &str) -> Option<&Observed> {
        let chat = held_by(key);
        let own = self.listed.get(process);
        let shows = |agent: &&Observed| held_by(&agent.key) == chat;
        own.filter(shows)
            .or_else(|| self.listed.values().find(shows))
            .or(own)
    }

    /// Whether `entry`'s own process was last listed with its conversation.
    pub(super) fn shows(&self, entry: &Entry) -> bool {
        self.listed
            .get(&process_of(entry))
            .is_some_and(|agent| held_by(&agent.key) == held_by(&entry.conversation()))
    }

    /// The processes at work now, to keep across a restart.
    pub(super) fn running(&self) -> Turns {
        let running: BTreeMap<_, _> = self
            .states
            .iter()
            .flatten()
            .filter(|(_, shown)| matches!(shown.state.as_str(), "running" | BACKGROUND))
            .map(|(process, shown)| {
                let Shown { state, chat, .. } = shown.clone();
                (process.clone(), (state, chat))
            })
            .collect();
        running.into_iter().take(RUNNING_KEPT).collect()
    }

    pub(super) fn observe(&mut self, listing: &[serde_json::Value], now: Instant) {
        let baseline = self.states.is_none();
        let mut states = HashMap::new();
        let mut listed = HashMap::new();
        let now_ms = chrono::Utc::now().timestamp_millis();
        for agent in listing {
            let (Some(process), Some(provider), Some(key)) = (
                agent["process_key"].as_str(),
                agent["provider"].as_str(),
                agent["conversation_key"].as_str(),
            ) else {
                continue;
            };
            if !vendetta_agents::agents::harness::capabilities(provider).launchable {
                continue;
            }
            // Another worker's agent, listed with a coordinator: its own worker
            // alerts the owner and tells its managers. Told here too, a manager
            // heard each of its turns twice, the second under a key no `ack` settled.
            if vendetta_protocol::worker_identity(process).is_some()
                || vendetta_protocol::worker_identity(key).is_some()
            {
                continue;
            }
            let sandboxed = vendetta_protocol::sandbox_identity(process).is_some();
            // Running only for background work its ended turn left: its own state,
            // whose start is the turn's end.
            let jobs = agent["background"]["jobs"].as_u64();
            let state = match agent["state"].as_str().unwrap_or("") {
                "running" if jobs.is_some() => BACKGROUND.to_owned(),
                state => state.to_owned(),
            };
            if state == BACKGROUND {
                // The end held back has work going on after all: a subagent its
                // own command's end woke a moment later. The owner hears once
                // that is over too.
                for (_, held) in &mut self.pending {
                    if held.process == process
                        && held.activity == Activity::Completed
                        && !held.events.is_empty()
                    {
                        held.background = jobs.unwrap_or(1).max(1) as usize;
                    }
                }
            }
            let question = agent["question_pending"].as_bool().unwrap_or(false);
            let chat = held_by(key);
            // An agent first listed after the baseline, as one that started
            // and asked before a listing showed it, changed from nothing.
            let previous = self.states.as_ref().and_then(|states| {
                states.get(process).or_else(|| {
                    agent["updated_ms"]
                        .as_i64()
                        .is_some_and(|at| at > self.baseline_ms)
                        .then_some(&UNSEEN)
                })
            });
            if state == "running" {
                if let Some(at) = agent["turn_started_ms"].as_i64() {
                    self.started.insert(process.to_owned(), at);
                } else if previous.is_some_and(|last| last.state != "running") {
                    self.started.entry(process.to_owned()).or_insert(now_ms);
                }
                // A turn that began after a quiet one's told end is a later
                // turn: its end alerts as any does.
                if let (Some(started), Some((_, ended))) =
                    (self.started.get(process), self.quiet_ended.get(&chat))
                    && started > ended
                {
                    self.quiet_ended.remove(&chat);
                }
            }
            let failed_turn = vendetta_agents::agents::discovery::failed_turn(process);
            #[cfg(test)]
            let failed_turn = failed_turn.or_else(|| self.failed_now.get(process).cloned());
            // Only a listing that shows this failure takes it as seen: discovery
            // may know of one that a listing still to come tells, while this
            // one shows the failure before it.
            let shown_failed = agent["detail"]
                .as_str()
                .filter(|detail| detail.starts_with("Agent error"))
                .and(agent["updated_ms"].as_i64());
            let failed_unseen = match failed_turn
                .filter(|(_, at)| shown_failed.is_some_and(|shown| shown >= *at))
            {
                Some((turn, _)) => {
                    let unseen = self.failed.get(process) != Some(&turn);
                    self.failed.insert(process.to_owned(), turn);
                    // A record written late, as after a restart, of a turn that
                    // failed long ago is no news.
                    unseen
                        && agent["updated_ms"]
                            .as_i64()
                            .is_some_and(|at| now_ms.saturating_sub(at) < RUNNING_FRESH_MS)
                }
                None => false,
            };
            // Another approval opened beside one still open, a subagent's say: as
            // above, news once the listing that shows it comes.
            let opened = vendetta_agents::agents::discovery::approval_opened(process);
            #[cfg(test)]
            let opened = opened.or_else(|| self.opened_now.get(process).copied());
            let another = opened
                .filter(|at| {
                    state == "approval"
                        && agent["updated_ms"]
                            .as_i64()
                            .is_some_and(|shown| shown >= *at)
                })
                .is_some_and(|at| {
                    let seen = self.opened.insert(process.to_owned(), at);
                    seen.is_some_and(|seen| at > seen)
                });
            // Unknown, as while a helper or the worker restarts, is no change:
            // the last known state holds, so a turn that ends meanwhile is told.
            if state == "unknown"
                && let Some(previous) = previous
            {
                states.insert(process.to_owned(), previous.clone());
            } else if let Some(last) = previous {
                let was = last.state.as_str();
                let detail = agent["detail"].as_str().unwrap_or("");
                // A terminal that went to another conversation ended no turn:
                // it journals itself how that one's last did.
                let moved = !last.chat.is_empty()
                    && last.chat != chat
                    && vendetta_agents::agents::harness::terminals_record(provider);
                let activity = match state.as_str() {
                    "approval" if was != "approval" || another => Some(Activity::Approval),
                    "limited" if was != "limited" => Some(Activity::Limited),
                    "input" if question && !(was == "input" && last.question) => {
                        Some(Activity::Input)
                    }
                    BACKGROUND | "idle" | "input" if moved => None,
                    BACKGROUND if was == "running" => Some(Activity::Completed),
                    "idle" | "input"
                        if (was == "running" || was == BACKGROUND) && detail != "Interrupted" =>
                    {
                        let refused = !agent["auth_failed"].is_null();
                        Some(if refused || detail.starts_with("Agent error") {
                            Activity::Error
                        } else {
                            Activity::Completed
                        })
                    }
                    // A turn may fail before any listing shows it running.
                    "idle" | "input" if failed_unseen && !question => Some(Activity::Error),
                    _ => None,
                };
                let turn_started_ms = if activity == Some(Activity::Completed) {
                    self.started.remove(process)
                } else {
                    if !matches!(state.as_str(), "running" | BACKGROUND) {
                        self.started.remove(process);
                    }
                    None
                };
                // A sandbox's agent: the sandbox's activity feed tells it
                // (`take_activity`). Told here too, a manager heard its turn twice,
                // once under each project name, whenever the feed came after the hold.
                let updated_ms = agent["updated_ms"].as_i64().unwrap_or(0);
                let session = agent["session_id"].as_str().unwrap_or("");
                let events =
                    vendetta_agents::agents::discovery::events(process, session, updated_ms);
                #[cfg(test)]
                let events = self.events_now.get(process).cloned().unwrap_or(events);
                // What a harness that names its events left unnamed here, its
                // journal tells, except a usage limit, which no journal does.
                let events = events.or((state == "limited").then(Vec::new));
                if let (Some(activity), Some(events)) = (activity.filter(|_| !sandboxed), events) {
                    self.pending.push((
                        now + vendetta_protocol::timer("ALERT_HOLD", HOLD),
                        Observed {
                            process: process.to_owned(),
                            provider: provider.to_owned(),
                            session: session.to_owned(),
                            project: shown_project(agent),
                            master: agent["master"] == true,
                            activity,
                            title: agent["title"].as_str().unwrap_or("").to_owned(),
                            key: key.to_owned(),
                            detail: agent["detail"].as_str().unwrap_or("").to_owned(),
                            pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                            updated_ms,
                            turn_started_ms,
                            events,
                            quiet: agent["quiet"] == true,
                            background: if state == BACKGROUND {
                                jobs.unwrap_or(1).max(1) as usize
                            } else {
                                0
                            },
                            // A host agent: the host's mutes say.
                            muted: false,
                        },
                    ));
                }
            } else if !matches!(state.as_str(), "running" | BACKGROUND | "unknown") {
                self.started.remove(process);
            }
            states.entry(process.to_owned()).or_insert(Shown {
                state,
                question,
                chat,
            });
            listed.insert(
                process.to_owned(),
                Observed {
                    process: process.to_owned(),
                    provider: provider.to_owned(),
                    session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                    project: shown_project(agent),
                    master: agent["master"] == true,
                    activity: Activity::Stopped,
                    title: agent["title"].as_str().unwrap_or("").to_owned(),
                    key: key.to_owned(),
                    detail: String::new(),
                    pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                    updated_ms: 0,
                    turn_started_ms: None,
                    events: Vec::new(),
                    quiet: false,
                    background: 0,
                    muted: muted_there(agent),
                },
            );
        }
        // An agent no longer listed exited only once its process is gone.
        for (process, mut agent) in std::mem::replace(&mut self.listed, listed) {
            if !states.contains_key(&process) && process_gone(&process) {
                self.started.remove(&process);
                agent.updated_ms = now_ms;
                self.exited.push(agent);
            }
        }
        // A process a listing missed while it still runs keeps its state.
        for (process, previous) in self.states.take().into_iter().flatten() {
            if !states.contains_key(&process) && !process_gone(&process) {
                states.insert(process, previous);
            }
        }
        // The first listing is a baseline, but for the turns kept running: a
        // restart never replays old turns.
        if baseline {
            self.baseline_ms = now_ms;
        }
        self.states = Some(states);
        // One a listing missed keeps what was told of it while it still runs.
        let states = self.states.as_ref();
        let live = |process: &str| {
            states.is_some_and(|states| states.contains_key(process)) || !process_gone(process)
        };
        self.failed.retain(|process, _| live(process));
        self.opened.retain(|process, _| live(process));
    }

    /// The agents that exited since the last call.
    pub(super) fn exits(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.exited)
    }

    pub(super) fn alerted(&mut self, chat: Option<String>, now: Instant, at_ms: i64) {
        if let Some(chat) = chat {
            self.recent.insert(chat, (now, at_ms));
        }
    }

    /// An event told a quiet turn's end, at `at_ms`.
    pub(super) fn quiet_ended(&mut self, chat: String, now: Instant, at_ms: i64) {
        self.quiet_ended.insert(chat, (now, at_ms));
    }

    pub(super) fn due(&mut self, now: Instant) -> Vec<Observed> {
        let repeat = vendetta_protocol::timer("ALERT_REPEAT", REPEAT);
        self.recent
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < repeat);
        self.quiet_ended
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < repeat);
        let (due, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.pending = held;
        let mut alerts = Vec::new();
        for (_, observed) in due {
            // A quiet turn's end is no alert, nor does it hold back the next.
            let chat = held_by(&observed.key);
            if observed.activity == Activity::Completed
                && (observed.quiet
                    || self.quiet_ended.get(&chat).is_some_and(|(_, at_ms)| {
                        *at_ms == 0
                            || observed.updated_ms == 0
                            || observed.updated_ms.abs_diff(*at_ms) < repeat.as_millis() as u64
                    }))
            {
                continue;
            }
            // A turn that resumed or ended within the hold was a flicker, not an alert.
            let current = self
                .states
                .as_ref()
                .and_then(|states| states.get(&observed.process));
            // One alert per conversation within the window, by when each
            // happened where both say: a notifier behind under load takes
            // two questions seconds apart at once, and both are news.
            // A failure soon after another event is news too: only its own
            // hook's copy, of the same moment, holds it back. One its harness
            // names is told once by that name (`Told`).
            let window = if observed.activity == Activity::Error {
                repeat.min(SAME_FAILURE)
            } else {
                repeat
            };
            let repeated = observed.events.is_empty()
                && self.recent.get(&chat).is_some_and(|(_, at_ms)| {
                    *at_ms == 0
                        || observed.updated_ms == 0
                        || observed.updated_ms.abs_diff(*at_ms) < window.as_millis() as u64
                });
            if repeated || current.is_none_or(|shown| shown.state == "running") {
                continue;
            }
            // Its managers' early word holds back nobody's alert once the work ends.
            if observed.background == 0 {
                self.recent.insert(chat, (now, observed.updated_ms));
            }
            alerts.push(observed);
        }
        alerts
    }
}
