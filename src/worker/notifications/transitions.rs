//! Agent state transition tracking, `running.json` restart persistence,
//! and held alerts awaiting UI display (`Awaiting`).

use super::router::{Message, SandboxBudget, held_by, muted_there, process_gone, shown_project};
use super::{HOLD, REPEAT, SHOWN_WAIT};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_agents::agents::history::Activity;
use vendetta_agents::agents::relay;
use vendetta_protocol::history::owner_only;

/// The state transitions give an agent running only for the background work its
/// ended turn left.
const BACKGROUND: &str = "background";

/// What a worker that restarts, as a deploy does, goes on from ([`Kept`]).
pub(super) const RUNNING_FILE: &str = "running.json";
/// How often the kept list is rewritten while unchanged, proving it current.
pub(super) const RUNNING_REFRESH: Duration = Duration::from_secs(60);
/// How old a kept list a starting worker still takes.
pub(super) const RUNNING_FRESH_MS: i64 = 5 * 60_000;
/// The most processes kept in each list, and the file's bound.
const RUNNING_KEPT: usize = 128;
const RUNNING_BYTES: u64 = 256 * 1024;

/// The turns running, and those whose end is still to be told, so that a
/// restart loses none and repeats none.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub(super) saved_ms: i64,
    /// The processes whose turn the last listing saw running.
    pub(super) processes: Vec<String>,
    /// Those whose last event waits to be told, here or in the managers' relay.
    pub(super) untold: Vec<String>,
    /// Those running only for background work their ended turn left.
    pub(super) waiting: Vec<String>,
    /// Those at their harness's sign-in or setup screen, told already.
    pub(super) setups: Vec<String>,
    /// The turn end each process last told of.
    pub(super) told: BTreeMap<String, End>,
    /// The events the owner was alerted of within the repeat window.
    pub(super) alerts: Vec<Alerted>,
    /// The failed turns told last.
    pub(super) failures: Vec<Failure>,
    /// What the managers' relay still held.
    pub(super) owed: BTreeMap<String, relay::Owed>,
    /// The last turn the managers of each waiting member heard of.
    pub(super) heard: BTreeMap<String, relay::Heard>,
}

impl Kept {
    pub(super) fn load(dir: &Path) -> Option<Self> {
        vendetta_protocol_rt::load_json(&dir.join(RUNNING_FILE), RUNNING_BYTES).ok()
    }

    pub(super) fn save(&self, dir: &Path) -> anyhow::Result<()> {
        vendetta_protocol_rt::write_private(&dir.join(RUNNING_FILE), &serde_json::to_vec(self)?)
    }
}

/// A turn's end: when, by its record, which keeps that time while the work it
/// left comes and goes, and whether it completed or failed.
pub(super) type End = (i64, Activity);

/// An event the owner was alerted of.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Alerted {
    chat: String,
    activity: Activity,
    /// When it happened; 0 when unknown.
    at_ms: i64,
    /// Its harness's sign-in or setup, which is no other question.
    #[serde(default)]
    setup: bool,
}

impl Alerted {
    /// Whether `observed`, of the same chat, is this event, dated up to
    /// `apart` from it.
    fn is(&self, observed: &Observed, apart: Duration) -> bool {
        let dated = self.at_ms > 0 && observed.updated_ms > 0;
        let between = self.at_ms.abs_diff(observed.updated_ms);
        let (told, seen) = (self.activity, observed.activity);
        (told == seen || told == Activity::Error && seen == Activity::Completed)
            && self.setup == observed.setup()
            && (!dated || between < apart.as_millis() as u64)
    }
}

/// A failed turn that was told, so that another terminal showing its session,
/// a listing, or the next worker does not tell it again.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Failure {
    pub(super) chat: String,
    pub(super) process: String,
    /// The harness's id of the turn, where it names one.
    pub(super) turn: Option<String>,
    pub(super) at_ms: i64,
    /// Its managers have yet to hear of it: told again to them, its chat noted.
    pub(super) owed: bool,
}

impl Failure {
    /// Whether `self`, told, is `other`, whose turn began at `began_ms` where
    /// that is known. Terminals date one failure apart, so between them only
    /// the turn's id tells; within one process so does the turn's beginning, as
    /// a harness may name two turns by the one prompt they answer.
    fn is(&self, other: &Self, began_ms: Option<i64>) -> bool {
        let named = self.turn.as_ref().zip(other.turn.as_ref());
        let named = named.map(|(told, turn)| told == turn);
        if self.process != other.process {
            return self.chat == other.chat && named == Some(true);
        }
        let before = began_ms.map(|began| began <= self.at_ms);
        self.at_ms == other.at_ms && self.at_ms > 0
            || match named {
                Some(same) => same && before != Some(false),
                None => before == Some(true),
            }
    }
}

/// The previous state of an agent no listing showed yet.
static UNSEEN: (String, bool) = (String::new(), false);

/// Alerts from observed agent state, for harnesses whose turns record no hook
/// activity. A hook alert for the same conversation wins.
#[derive(Default)]
pub(super) struct Transitions {
    /// The previous listing's state and pending question, by process.
    pub(super) states: Option<HashMap<String, (String, bool)>>,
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
    /// The processes whose last turn's end was seen to be a refused login.
    refused: HashSet<String>,
    /// When the newest approval each process waits on opened, as a listing showed it.
    pub(super) opened: HashMap<String, i64>,
    /// What a test says discovery knows, its processes being names alone.
    #[cfg(test)]
    pub(super) failed_now: HashMap<String, (String, i64)>,
    #[cfg(test)]
    pub(super) opened_now: HashMap<String, i64>,
    pub(super) pending: Vec<(Instant, Observed)>,
    /// The alerts within the repeat window, and when each was processed.
    recent: Vec<(Instant, Alerted)>,
    /// When a listing last showed each process waiting for nobody, or another
    /// approval opened: a question or approval after it is a new one.
    went_on: HashMap<String, i64>,
    /// Quiet turns' ends an event told, by chat: when each was processed, and
    /// when it happened (0 when unknown). They hold back only a listing's
    /// showing of that same end.
    pub(super) quiet_ended: HashMap<String, (Instant, i64)>,
    /// The turn end last told of each process: a server that stops listening
    /// for a while and serves again ends no turn anew.
    pub(super) told: HashMap<String, End>,
    /// The failed turns told, newest last.
    failures: VecDeque<Failure>,
    /// The processes whose told end the clock, set back since, puts ahead of
    /// now: what ends before it may be news.
    ahead: HashSet<String>,
    /// What the last worker alerted of, as [`Kept::alerts`]: an event told by
    /// its hook alone is not told again by the listing.
    alerted: Vec<Alerted>,
    /// The conversation and turn end of each process last seen running only
    /// for background work.
    waiting: HashMap<String, (String, i64)>,
    /// The processes last seen at their harness's sign-in or setup screen,
    /// whose agents never reported and so date nothing.
    setups: HashSet<String>,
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
    /// When its process last went on before this ([`Transitions::went_on`]).
    pub(super) went_on_ms: i64,
    /// The harness's id of a failed turn.
    pub(super) turn: Option<String>,
    /// Its failure's note is in its chat already.
    pub(super) noted: bool,
    /// A manager's turn a team update started, which alerts nobody.
    pub(super) quiet: bool,
    /// A finished turn's background work still running.
    pub(super) background: usize,
    /// A sandbox's agent its sandbox mutes, as the listing says (#262).
    pub(super) muted: bool,
    /// A finished turn the owner's windows hold back: its managers alone hear it.
    pub(super) managers_only: bool,
    /// When its process's next turn began, if it has.
    pub(super) next_started_ms: Option<i64>,
}

impl Observed {
    /// Whether it waits at its harness's sign-in or setup screen.
    fn setup(&self) -> bool {
        self.activity == Activity::Input && owner_only(&self.detail)
    }
}

/// Due alerts held until a plugin that shows agents' replies, the app, shows
/// their chat as listed when they fired, or [`SHOWN_WAIT`] passes.
#[derive(Default)]
pub(super) struct Awaiting {
    pub(super) held: Vec<Held>,
    /// What sandboxes' agents may still alert the owner of.
    pub(super) budget: SandboxBudget,
    /// Quiet turns whose end an event told, by process, chat, and when it happened,
    /// for [`Transitions`] to take: a listing showing the same end later is
    /// no alert either, whatever its own quiet mark says by then.
    pub(super) quiet_ended: Vec<(String, String, i64)>,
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
    /// A starting worker's: the turns its predecessor saw running or never told
    /// the end of, when it kept them recently, are its first listing's previous
    /// state; otherwise that listing is a baseline.
    pub(super) fn resumed(kept: Option<Kept>, now_ms: i64) -> Self {
        let told = kept.as_ref().map(|kept| kept.told.clone());
        let alerted = kept.as_ref().map(|kept| kept.alerts.clone());
        let failures = kept.as_ref().map(|kept| kept.failures.clone());
        let setups = kept.as_ref().map(|kept| kept.setups.clone());
        let states = kept
            .filter(|kept| (0..RUNNING_FRESH_MS).contains(&now_ms.saturating_sub(kept.saved_ms)))
            .map(|kept| {
                let running = kept.processes.into_iter().chain(kept.untold);
                let waiting = kept.waiting.into_iter();
                running
                    .map(|process| (process, ("running".to_owned(), false)))
                    .chain(waiting.map(|process| (process, (BACKGROUND.to_owned(), false))))
                    .collect()
            });
        Self {
            baseline_ms: if states.is_some() { now_ms } else { 0 },
            states,
            told: told.into_iter().flatten().collect(),
            alerted: alerted.unwrap_or_default(),
            failures: failures.into_iter().flatten().collect(),
            setups: setups.into_iter().flatten().collect(),
            ..Self::default()
        }
    }

    /// The processes whose turn runs now, to keep across a restart.
    pub(super) fn running(&self) -> Vec<String> {
        let mut running: Vec<String> = self
            .states
            .iter()
            .flatten()
            .filter(|(_, (state, _))| state == "running")
            .map(|(process, _)| process.clone())
            .collect();
        running.sort();
        running.truncate(RUNNING_KEPT);
        running
    }

    /// What the next worker goes on from. `relaying` are the processes whose
    /// event the managers' relay still holds: not told yet.
    pub(super) fn kept(&self, relaying: &HashSet<String>, saved_ms: i64) -> Kept {
        let mut untold: Vec<String> = relaying
            .iter()
            .chain(self.pending.iter().map(|(_, observed)| &observed.process))
            .cloned()
            .collect();
        untold.sort();
        untold.dedup();
        untold.truncate(RUNNING_KEPT);
        let mut told: Vec<(&String, &End)> = self
            .told
            .iter()
            .filter(|(process, _)| !relaying.contains(*process))
            .collect();
        told.sort_by_key(|(process, (at_ms, _))| (std::cmp::Reverse(*at_ms), *process));
        told.truncate(RUNNING_KEPT);
        let ended = self
            .states
            .iter()
            .flatten()
            .filter(|(process, (state, _))| {
                state == BACKGROUND && untold.binary_search(process).is_err()
            });
        let mut waiting = Vec::new();
        let mut heard = BTreeMap::new();
        for (process, _) in ended {
            let end = self.waiting.get(process);
            if end.is_some_and(|(_, at_ms)| self.already_told(process, *at_ms, Activity::Completed))
            {
                continue;
            }
            waiting.push(process.clone());
            if let Some((member, _)) = end
                && let Some(turn) = relay::last_told(member)
            {
                heard.insert(member.clone(), turn);
            }
        }
        waiting.sort();
        waiting.truncate(RUNNING_KEPT);
        // One its managers wait for is told again, to them.
        let relayed_chats: HashSet<String> = relaying
            .iter()
            .filter_map(|process| self.listed.get(process))
            .map(|listed| held_by(&listed.key))
            .collect();
        let alerts = self.recent.iter().rev().map(|(_, alerted)| alerted);
        let alerts =
            alerts.filter(|alerted| alerted.at_ms > 0 && !relayed_chats.contains(&alerted.chat));
        let failures = self.failures.iter().cloned().map(|failure| Failure {
            owed: failure.owed || relayed_chats.contains(&failure.chat),
            ..failure
        });
        let mut setups: Vec<String> = self.setups.iter().cloned().collect();
        setups.retain(|process| untold.binary_search(process).is_err());
        setups.sort();
        setups.truncate(RUNNING_KEPT);
        Kept {
            saved_ms,
            setups,
            failures: failures.collect(),
            alerts: alerts.take(RUNNING_KEPT).cloned().collect(),
            owed: BTreeMap::new(),
            processes: self.running(),
            told: told
                .into_iter()
                .map(|(process, end)| (process.clone(), *end))
                .collect(),
            untold,
            waiting,
            heard,
        }
    }

    /// Keeps that the turn `process` ended at `at_ms` was told.
    pub(super) fn ended(&mut self, process: &str, activity: Activity, at_ms: i64) {
        if at_ms > 0 && matches!(activity, Activity::Completed | Activity::Error) {
            self.told.insert(process.to_owned(), (at_ms, activity));
            self.ahead.remove(process);
        }
    }

    /// Takes `failure` as told, by a turn that began at `began_ms`. None when
    /// it was told before; else whether its chat's note is there already.
    pub(super) fn failure(&mut self, failure: Failure, began_ms: Option<i64>) -> Option<bool> {
        let mut told = false;
        let mut owed = false;
        for known in &mut self.failures {
            if known.is(&failure, began_ms) {
                told = true;
                owed |= std::mem::take(&mut known.owed);
            }
        }
        if !self.failures.contains(&failure) {
            self.failures.push_back(failure);
        }
        while self.failures.len() > RUNNING_KEPT {
            self.failures.pop_front();
        }
        (!told || owed).then_some(told)
    }

    /// Whether that end was told, or one after it: the work a turn left ends
    /// as it wakes the next, whose own end may be told first.
    fn already_told(&self, process: &str, at_ms: i64, activity: Activity) -> bool {
        self.told.get(process).is_some_and(|(told_ms, told)| {
            (at_ms, activity) == (*told_ms, *told)
                || activity == Activity::Completed
                    && (1..*told_ms).contains(&at_ms)
                    && !self.ahead.contains(process)
        })
    }

    pub(super) fn observe(&mut self, listing: &[serde_json::Value], now: Instant) {
        let baseline = self.states.is_none();
        let mut states = HashMap::new();
        let mut listed = HashMap::new();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let ahead = self.told.iter().filter(|(_, (at_ms, _))| *at_ms > now_ms);
        self.ahead.extend(ahead.map(|(process, _)| process.clone()));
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
                let ended = agent["updated_ms"].as_i64().unwrap_or(0);
                self.waiting
                    .insert(process.to_owned(), (key.to_owned(), ended));
            }
            let question = agent["question_pending"].as_bool().unwrap_or(false);
            // Its harness's sign-in or setup came up, or made way for another
            // question: news though it asked before. An agent that never reported
            // and shows nothing may only be unread yet, as after a restart, or be
            // signing in: the screen coming back is the same one.
            let setup =
                state == "input" && question && owner_only(agent["detail"].as_str().unwrap_or(""));
            let undated = agent["updated_ms"].as_i64().unwrap_or(0) == 0;
            let turned = if state == "unknown" || state == "idle" && undated {
                false
            } else if setup {
                self.setups.insert(process.to_owned())
            } else {
                self.setups.remove(process)
            };
            // An agent first listed after the baseline, as one that started
            // and asked before a listing showed it, changed from nothing.
            let previous = self.states.as_ref().and_then(|states| {
                states.get(process).or_else(|| {
                    let changed = agent["updated_ms"]
                        .as_i64()
                        .is_some_and(|at| at > self.baseline_ms);
                    (changed || setup && turned).then_some(&UNSEEN)
                })
            });
            if state == "running" {
                if let Some(at) = agent["turn_started_ms"].as_i64() {
                    self.started.insert(process.to_owned(), at);
                } else if previous.is_some_and(|(was, _)| was == BACKGROUND) {
                    self.started.insert(process.to_owned(), now_ms);
                } else if previous.is_some_and(|(was, _)| was != "running") {
                    self.started.entry(process.to_owned()).or_insert(now_ms);
                }
                // A turn that began after a quiet one's told end is a later
                // turn: its end alerts as any does.
                let chat = held_by(key);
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
            let shown_failed = agent["updated_ms"].as_i64().filter(|_| {
                !agent["auth_failed"].is_null()
                    || (agent["detail"].as_str())
                        .is_some_and(|detail| detail.starts_with("Agent error"))
            });
            let failed_turn =
                failed_turn.filter(|(_, at)| shown_failed.is_some_and(|shown| shown >= *at));
            let turn = failed_turn.as_ref().map(|(turn, _)| turn.clone());
            let failed_unseen = match failed_turn {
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
            let detail = agent["detail"].as_str().unwrap_or("");
            let refused = !agent["auth_failed"].is_null();
            // Claude may say its turn ended before it says the login was refused.
            let newly_refused = match state.as_str() {
                "idle" | "input" => refused && self.refused.insert(process.to_owned()),
                "running" => {
                    self.refused.remove(process);
                    false
                }
                _ => false,
            };
            // A prompt read off its screen, agy's, is no pending question.
            let prompted = state == "input"
                && !refused
                && Activity::of(vendetta_protocol::State::Input, detail) == Activity::Input;
            let waits = match state.as_str() {
                "approval" => !another,
                "input" => question || prompted,
                state => matches!(state, "limited" | "unknown"),
            };
            if !waits {
                let at_ms = agent["updated_ms"].as_i64().unwrap_or(0);
                self.went_on.insert(process.to_owned(), at_ms);
            }
            // Unknown, as while a helper or the worker restarts, is no change:
            // the last known state holds, so a turn that ends meanwhile is told.
            if state == "unknown"
                && let Some(previous) = previous
            {
                states.insert(process.to_owned(), previous.clone());
            } else if let Some((was, asked)) = previous {
                // Nothing known of it before, as in a worker's first listing: an old one.
                let newly_refused = newly_refused && was != "unknown";
                let activity = match state.as_str() {
                    "approval" if was != "approval" || another => Some(Activity::Approval),
                    "limited" if was != "limited" => Some(Activity::Limited),
                    "input" if question && (turned || !setup && !(was == "input" && *asked)) => {
                        Some(Activity::Input)
                    }
                    BACKGROUND if was == "running" => Some(Activity::Completed),
                    "idle" | "input"
                        if (was == "running" || was == BACKGROUND) && detail != "Interrupted" =>
                    {
                        Some(if prompted {
                            Activity::Input
                        } else if refused || detail.starts_with("Agent error") {
                            Activity::Error
                        } else {
                            Activity::Completed
                        })
                    }
                    // A turn may fail before any listing shows it running.
                    "idle" | "input" if (failed_unseen || newly_refused) && !question => {
                        Some(Activity::Error)
                    }
                    _ => None,
                };
                // That turn's end, still held, was this failure.
                let corrected = (newly_refused && was != "running")
                    .then(|| {
                        self.pending.iter().rposition(|(_, held)| {
                            held.process == process
                                && held.activity == Activity::Completed
                                && Some(held.updated_ms) == agent["updated_ms"].as_i64()
                        })
                    })
                    .flatten()
                    .and_then(|at| self.pending.remove(at).1.turn_started_ms);
                let turn_started_ms = match state.as_str() {
                    "running" => None,
                    // Its turn's end is told again once that work ends.
                    BACKGROUND => self.started.get(process).copied(),
                    _ => self.started.remove(process).or(corrected),
                };
                // A sandbox's agent: the sandbox's activity feed tells it
                // (`take_activity`). Told here too, a manager heard its turn twice,
                // once under each project name, whenever the feed came after the hold.
                if let Some(activity) = activity.filter(|_| !sandboxed) {
                    self.pending.push((
                        now + vendetta_protocol::timer("ALERT_HOLD", HOLD),
                        Observed {
                            process: process.to_owned(),
                            provider: provider.to_owned(),
                            session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                            project: shown_project(agent),
                            master: agent["master"] == true,
                            activity,
                            title: agent["title"].as_str().unwrap_or("").to_owned(),
                            key: key.to_owned(),
                            detail: agent["detail"].as_str().unwrap_or("").to_owned(),
                            pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                            updated_ms: agent["updated_ms"].as_i64().unwrap_or(0),
                            turn_started_ms,
                            went_on_ms: self.went_on.get(process).copied().unwrap_or(0),
                            turn: turn.filter(|_| activity == Activity::Error),
                            noted: false,
                            quiet: agent["quiet"] == true
                                && !relay::marked_after(
                                    key,
                                    agent["updated_ms"].as_i64().unwrap_or(0),
                                ),
                            background: if state == BACKGROUND {
                                jobs.unwrap_or(1).max(1) as usize
                            } else {
                                0
                            },
                            // A host agent: the host's mutes say.
                            muted: false,
                            managers_only: false,
                            next_started_ms: None,
                        },
                    ));
                }
            } else if !matches!(state.as_str(), "running" | BACKGROUND | "unknown") {
                self.started.remove(process);
            }
            states
                .entry(process.to_owned())
                .or_insert((state, question));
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
                    went_on_ms: 0,
                    turn: None,
                    noted: false,
                    quiet: false,
                    background: 0,
                    muted: muted_there(agent),
                    managers_only: false,
                    next_started_ms: None,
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
        self.refused.retain(|process| live(process));
        self.went_on.retain(|process, _| live(process));
        self.told.retain(|process, _| live(process));
        self.ahead.retain(|process| live(process));
        self.waiting.retain(|process, _| live(process));
        self.setups.retain(|process| live(process));
    }

    /// The agents that exited since the last call.
    pub(super) fn exits(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.exited)
    }

    pub(super) fn alerted(&mut self, chat: String, activity: Activity, now: Instant, at_ms: i64) {
        let alerted = Alerted {
            chat,
            activity,
            at_ms,
            setup: false,
        };
        self.recent.push((now, alerted));
    }

    /// Whether the owner was alerted of `observed` within the window. Dates a
    /// moment apart are one event's. Further apart, a question, approval or limit
    /// is another once its agent went on in between, and so is a turn that
    /// finished after a failed one. A turn that finished soon after another
    /// alerts nobody (`managers_only`).
    fn repeated(&self, observed: &Observed, chat: &str, window: Duration) -> bool {
        let mut recent = self.recent.iter().map(|(_, alerted)| alerted);
        recent.any(|alerted| {
            let another = match observed.activity {
                Activity::Completed => {
                    alerted.activity == Activity::Error && self.another_turn(observed, chat)
                }
                _ => observed.went_on_ms > alerted.at_ms,
            };
            let apart = if another {
                window.min(relay::SAME_EVENT)
            } else {
                window
            };
            alerted.chat == chat && alerted.is(observed, apart)
        })
    }

    /// An event told a quiet turn's end, at `at_ms`: it alerts nobody, now or
    /// when work it left goes and comes.
    pub(super) fn quiet_ended(&mut self, chat: String, now: Instant, at_ms: i64) {
        self.quiet_ended.insert(chat, (now, at_ms));
    }

    /// When the turn after `observed`'s began: the one running now, or one
    /// that stopped since, in `later`.
    fn next_started<'a>(
        &self,
        observed: &Observed,
        later: impl Iterator<Item = &'a Observed>,
    ) -> Option<i64> {
        later
            .filter(|later| later.process == observed.process)
            .filter_map(|later| later.turn_started_ms)
            .chain(self.started.get(&observed.process).copied())
            .filter(|began| observed.updated_ms > 0 && *began >= observed.updated_ms)
            .min()
    }

    /// Whether `observed` ends a turn that began after the last end told of
    /// its chat, by any process that shows it. Undated, nothing tells them apart.
    fn another_turn(&self, observed: &Observed, chat: &str) -> bool {
        let shows = |process: &String| {
            *process == observed.process
                || (self.listed.get(process)).is_some_and(|listed| held_by(&listed.key) == chat)
        };
        let undated = |alerted: &Alerted| alerted.chat == chat && alerted.at_ms == 0;
        if observed.updated_ms == 0 || self.recent.iter().any(|(_, alerted)| undated(alerted)) {
            return false;
        }
        let told = self.told.iter().filter(|(process, _)| shows(process));
        told.map(|(_, (at_ms, _))| *at_ms)
            .max()
            .is_none_or(|told| observed.turn_started_ms.is_some_and(|began| began >= told))
    }

    pub(super) fn due(&mut self, now: Instant) -> Vec<Observed> {
        let repeat = vendetta_protocol::timer("ALERT_REPEAT", REPEAT);
        self.recent
            .retain(|(at, _)| now.saturating_duration_since(*at) < repeat);
        self.quiet_ended
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < repeat);
        let (due, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.pending = held;
        let mut alerts = Vec::new();
        for (index, (_, observed)) in due.iter().enumerate() {
            let mut observed = observed.clone();
            let later = due[index + 1..].iter().chain(&self.pending);
            observed.next_started_ms = self.next_started(&observed, later.map(|(_, later)| later));
            let (at_ms, activity) = (observed.updated_ms, observed.activity);
            // Told already: a server it left stopped listening for a while.
            if observed.background == 0 && self.already_told(&observed.process, at_ms, activity) {
                continue;
            }
            // A quiet turn's end is no alert, nor does it hold back the next.
            let chat = held_by(&observed.key);
            let failed = activity == Activity::Error;
            // The last worker told it, by its hook's time.
            let mut heard = self.alerted.iter().filter(|told| told.chat == chat);
            if observed.background == 0
                && !failed
                && heard.any(|told| told.is(&observed, relay::SAME_EVENT))
            {
                self.ended(&observed.process, activity, at_ms);
                continue;
            }
            if observed.activity == Activity::Completed
                && (observed.quiet
                    || self.quiet_ended.get(&chat).is_some_and(|(_, at_ms)| {
                        *at_ms == 0
                            || observed.updated_ms == 0
                            || observed.updated_ms.abs_diff(*at_ms) < repeat.as_millis() as u64
                    }))
            {
                if observed.background == 0 {
                    self.ended(&observed.process, activity, at_ms);
                }
                continue;
            }
            // A turn that resumed or ended within the hold was a flicker, not an
            // alert; one the next followed at once is news to its managers.
            let current = self
                .states
                .as_ref()
                .and_then(|states| states.get(&observed.process));
            // A failure is news however soon after another event (`failure`).
            let repeated = !failed && self.repeated(&observed, &chat, repeat);
            let resumed = current.is_some_and(|(state, _)| state == "running");
            if current.is_none() || resumed && observed.next_started_ms.is_none() {
                continue;
            }
            if repeated || resumed {
                observed.managers_only =
                    activity == Activity::Completed && self.another_turn(&observed, &chat);
                if resumed && !observed.managers_only {
                    continue;
                }
            }
            // Its managers' early word holds back nobody's alert once the work ends.
            if observed.background == 0 {
                self.ended(&observed.process, activity, at_ms);
            }
            if observed.managers_only {
                alerts.push(observed);
                continue;
            }
            if repeated {
                continue;
            }
            if failed {
                let failure = Failure {
                    chat: chat.clone(),
                    process: observed.process.clone(),
                    turn: observed.turn.clone(),
                    at_ms,
                    owed: false,
                };
                let Some(noted) = self.failure(failure, observed.turn_started_ms) else {
                    continue;
                };
                observed.noted = noted;
            }
            if observed.background == 0 {
                let setup = observed.setup();
                let alerted = Alerted {
                    chat,
                    activity,
                    at_ms,
                    setup,
                };
                self.recent.push((now, alerted));
            }
            alerts.push(observed);
        }
        alerts
    }
}
