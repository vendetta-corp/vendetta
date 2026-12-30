//! Quiet-turn tracking for manager team updates and quiet schedules.

use std::{collections::HashMap, sync::Mutex};

/// What made a turn quiet.
#[derive(Clone, Debug, PartialEq)]
enum Mark {
    Update,
    /// The quiet schedule of that id: clients fold only a team update's reply
    /// into its routine run, and only that schedule's own prompt leaves the
    /// turn quiet.
    Schedule(String),
}

/// A manager turn a team update started, which alerts nobody unless the
/// manager flags it. Kept in the worker's memory only: a restart forgets it,
/// so the reply alerts as any does.
#[derive(Clone, Debug)]
struct Quiet {
    /// When the update was sent, in Unix milliseconds.
    sent_ms: i64,
    /// When the first of the quiet turns it follows on, or itself, was marked:
    /// a turn that ended before is none of them.
    since_ms: i64,
    /// A listing showed the turn running.
    ran: bool,
    /// A listing showed the turn over.
    ended: bool,
    /// The latest `updated_ms` a listing showing it over had.
    ended_ms: i64,
    /// The latest `turn_started_ms` a listing showing it running had.
    started_ms: Option<i64>,
    /// When a listing first showed it over, by the worker's clock.
    ended_seen_ms: i64,
    /// One for each quiet prompt sent for it.
    marks: Vec<Mark>,
    /// The agent flagged it while it ran: quiet no more, its reply rings.
    flagged: bool,
    /// The quiet turn this one was marked after, over or still open: listed
    /// until this one runs, and back if this one's prompts do not go out.
    last: Option<Box<Quiet>>,
}

impl Quiet {
    fn new(sent_ms: i64) -> Self {
        Self {
            sent_ms,
            since_ms: sent_ms,
            ran: false,
            ended: false,
            ended_ms: 0,
            started_ms: None,
            ended_seen_ms: 0,
            marks: Vec::new(),
            flagged: false,
            last: None,
        }
    }

    /// Whether it ended over a minute ago. A clock that stepped back counts
    /// from now.
    fn over(&mut self, now_ms: i64) -> bool {
        self.ended_seen_ms = self.ended_seen_ms.min(now_ms);
        self.ended && now_ms - self.ended_seen_ms > QUIET_START_MS
    }

    fn by_schedule(&self) -> bool {
        self.marks.iter().any(|mark| *mark != Mark::Update)
    }

    /// Whether a running listing can still show this turn, not a later one.
    fn shown_by(&self, updated_ms: i64, turn_started_ms: Option<i64>) -> bool {
        match (self.started_ms, turn_started_ms) {
            (Some(bound), Some(at)) => at <= bound,
            (Some(_), None) => true,
            (None, at) => {
                !self.ended
                    || updated_ms <= self.ended_ms && at.is_none_or(|at| at <= self.ended_ms)
            }
        }
    }

    /// The turn before this one goes on, or cannot be told from it: one turn,
    /// with both's marks.
    fn join_last(&mut self) {
        if let Some(last) = self.last.take() {
            let marks = std::mem::take(&mut self.marks);
            let sent_ms = self.sent_ms;
            let flagged = self.flagged;
            *self = *last;
            self.sent_ms = sent_ms;
            self.flagged |= flagged;
            self.marks.extend(marks);
        }
    }
}

vendetta_instance::instance_local! {
    static QUIET: Mutex<Option<HashMap<String, Quiet>>> = Mutex::new(None);
}
/// How long an update sent to a manager not running may take to start its turn.
pub(super) const QUIET_START_MS: i64 = 60_000;

fn quiet_turns<T>(change: impl FnOnce(&mut HashMap<String, Quiet>) -> T) -> T {
    let mut quiet = QUIET
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    change(quiet.get_or_insert_with(HashMap::new))
}

/// Whether the turn a team update starts in the manager with these keys
/// alerts the owner as any reply does: its setting is on and it is not
/// muted, which always gets a quiet turn.
pub fn update_alerts(conversation: &str, process: &str) -> bool {
    if crate::agents::mutes::muted(&crate::agents::mutes::current(), conversation, process) {
        return false;
    }
    let teams = crate::agents::teams::current();
    let key = if teams.is_manager(conversation) || process.is_empty() {
        conversation
    } else {
        process
    };
    teams.alerts(key)
}

/// A team update is about to go to `manager`, which is not running: the turn
/// it starts is quiet.
pub fn begin_quiet(manager: &str, now_ms: i64) {
    begin(manager, now_ms, Mark::Update);
}

/// The prompt of quiet schedule `schedule` is about to go to `agent`: the turn
/// it starts is quiet, and a schedule's, not a team update's.
pub fn begin_scheduled_quiet(agent: &str, now_ms: i64, schedule: &str) {
    begin(agent, now_ms, Mark::Schedule(schedule.to_owned()));
}

/// Marks the turn one quiet prompt starts. Prompts going before it runs start
/// one turn, which keeps each one's mark.
fn begin(manager: &str, now_ms: i64, mark: Mark) {
    quiet_turns(|quiet| {
        let mut next = Quiet::new(now_ms);
        // A flagged turn is quiet no more: nothing of it to keep.
        if let Some(mut turn) = quiet.remove(manager).filter(|turn| !turn.flagged) {
            if turn.ran || turn.ended {
                next.last = (!turn.over(now_ms)).then(|| Box::new(turn));
            } else {
                next.last = turn.last;
                if now_ms - turn.sent_ms <= QUIET_START_MS {
                    next.marks = turn.marks;
                    next.since_ms = turn.since_ms;
                }
            }
            if let Some(last) = &next.last {
                next.since_ms = last.since_ms;
            }
        }
        next.marks.push(mark);
        quiet.insert(manager.to_owned(), next)
    });
}

/// Someone prompted `agent`: its turn is no quiet one, unless the prompt is
/// the one of the quiet schedule `by_schedule` that started the turn. A turn
/// flagged and still running stays flagged.
pub fn prompted(agent: &str, by_schedule: Option<&str>) {
    quiet_turns(|quiet| {
        let flagged = quiet
            .get(agent)
            .is_some_and(|turn| turn.flagged && !turn.ended);
        let own = by_schedule.is_some_and(|sender| {
            let mark = Mark::Schedule(sender.to_owned());
            quiet.get(agent).is_some_and(|turn| {
                turn.marks.contains(&mark)
                    || turn
                        .last
                        .as_ref()
                        .is_some_and(|last| last.marks.contains(&mark))
            })
        });
        if !own && !flagged {
            quiet.remove(agent);
        }
    });
}

/// A quiet schedule's prompt did not go out: its mark is undone, and any
/// other quiet prompt's is left.
pub fn end_scheduled_quiet(agent: &str) {
    unmark(agent, |mark| *mark != Mark::Update);
}

/// A team update did not go out: its mark is undone, and any other quiet
/// prompt's is left, an earlier update's too.
pub fn end_update_quiet(agent: &str) {
    unmark(agent, |mark| *mark == Mark::Update);
}

/// Undoes the latest mark that is `one`.
fn unmark(agent: &str, one: impl Fn(&Mark) -> bool) {
    quiet_turns(|quiet| {
        let Some(turn) = quiet.get_mut(agent) else {
            return;
        };
        if let Some(at) = turn.marks.iter().rposition(one) {
            turn.marks.remove(at);
        }
        if turn.marks.is_empty() {
            match turn.last.take() {
                Some(last) => *turn = *last,
                None => {
                    quiet.remove(agent);
                }
            }
        }
    });
}

/// `agent`'s turn is not quiet: someone else prompted it, or it was flagged.
pub fn end_quiet(agent: &str) {
    quiet_turns(|quiet| quiet.remove(agent));
}

/// Whether `agent`'s current or latest turn is quiet at `now_ms`: a turn a
/// listing showed over more than a minute ago is dropped, as a listing would,
/// so a turn that completes while nothing lists is not taken for it.
pub fn quiet(agent: &str, now_ms: i64) -> bool {
    quiet_turns(|quiet| match quiet.get(agent) {
        Some(turn) if turn.ended && now_ms - turn.ended_seen_ms > QUIET_START_MS => {
            quiet.remove(agent);
            false
        }
        turn => turn.is_some_and(|turn| !turn.flagged),
    })
}

/// Whether `agent`'s quiet mark is for a later turn than the one that ended at
/// `ended_ms`: an update that waited for a turn's end is sent right after it.
pub fn marked_after(agent: &str, ended_ms: i64) -> bool {
    quiet_turns(|quiet| {
        quiet
            .get(agent)
            .is_some_and(|turn| ended_ms > 0 && ended_ms < turn.since_ms)
    })
}

/// Whether `agent` flagged its current or latest turn for the owner.
fn flagged(agent: &str) -> bool {
    quiet_turns(|quiet| quiet.get(agent).is_some_and(|turn| turn.flagged))
}

/// Flags the caller's quiet turn as needing the owner, while it runs: its
/// reply alerts, and rings. False when no quiet turn of `agent` runs.
pub fn flag(agent: &str) -> bool {
    quiet_turns(|quiet| match quiet.get_mut(agent) {
        Some(turn) if !turn.ended => {
            turn.flagged = true;
            true
        }
        _ => false,
    })
}

/// An agent's state pauses its turn rather than ending it: an approval, a
/// bridge gone quiet, a question waiting.
fn paused(agent: &serde_json::Value) -> bool {
    matches!(agent["state"].as_str(), Some("approval" | "unknown"))
        || agent["state"] == "input" && agent["question_pending"] == true
}

/// Follows each quiet turn through a full `list_agents` listing, and marks
/// every entry `quiet`: true from the update's sending until the agent's next
/// turn starts, unless flagged or prompted by another; `flagged` instead, as
/// long, once flagged.
pub fn observe_quiet(agents: &mut [serde_json::Value], now_ms: i64) {
    quiet_turns(|quiet| {
        let listed: std::collections::HashSet<&str> = agents
            .iter()
            .filter_map(|agent| agent["conversation_key"].as_str())
            .collect();
        quiet.retain(|key, _| listed.contains(key.as_str()));
        for agent in agents.iter() {
            let Some(key) = agent["conversation_key"].as_str() else {
                continue;
            };
            let Some(turn) = quiet.get_mut(key) else {
                continue;
            };
            let running = agent["state"] == "running";
            let updated_ms = agent["updated_ms"].as_i64().unwrap_or(0);
            let turn_started_ms = agent["turn_started_ms"].as_i64();
            let changed = updated_ms > turn.sent_ms;
            if turn.last.as_mut().is_some_and(|last| last.over(now_ms)) {
                turn.last = None;
            }
            if running && let Some(last) = &turn.last {
                if !last.shown_by(updated_ms, turn_started_ms) {
                    turn.last = None;
                } else if last.ended && turn_started_ms.is_none_or(|at| last.started_ms != Some(at))
                {
                    // Older than one that showed that turn over.
                    continue;
                } else {
                    turn.join_last();
                }
            }
            if turn.over(now_ms) {
                // Long over: whatever runs now is a later turn, even when its
                // records' times do not say so.
                quiet.remove(key);
            } else if running && turn.ended {
                // The next turn started, unless the listing is older than one
                // that showed this turn over: each connection lists from its
                // own scan, and a slow one's comes after a newer one's. A
                // record time can repeat the end's (a Codex line without a
                // timestamp, two records in one millisecond), so a later turn
                // start says so too.
                //
                // With the quiet turn's own start known, only a later start is
                // the next turn: a listing that showed the turn idle for a
                // moment mid-turn (a long turn's tool calls) is not its end.
                match turn.started_ms {
                    Some(bound) if turn_started_ms.is_some_and(|at| at > bound) => {
                        quiet.remove(key);
                    }
                    Some(bound) if turn_started_ms == Some(bound) => {
                        // Still that turn, running again: its end is not yet seen.
                        turn.ended = false;
                        turn.ended_seen_ms = now_ms;
                    }
                    Some(_) => {}
                    None if updated_ms > turn.ended_ms
                        || turn_started_ms.is_some_and(|at| at > turn.ended_ms) =>
                    {
                        quiet.remove(key);
                    }
                    None => {}
                }
            } else if running {
                if turn_started_ms
                    .zip(turn.started_ms)
                    .is_some_and(|(at, bound)| at > bound)
                {
                    // A later start than the quiet turn's own: the next turn.
                    quiet.remove(key);
                    continue;
                }
                turn.ran = true;
                if let Some(at) = turn_started_ms {
                    turn.started_ms = Some(turn.started_ms.map_or(at, |known| known.max(at)));
                }
            } else if paused(agent) {
                // An approval or a question holds the turn, never ends it.
                // One reached before a listing showed the turn running says it ran.
                turn.ran |= changed && turn.last.is_none();
            } else if turn.ran || changed {
                // This turn, or a late record of the one before.
                let joined = turn.last.is_some();
                turn.join_last();
                if joined || !turn.ended {
                    turn.ended_seen_ms = now_ms;
                }
                turn.ended = true;
                turn.ended_ms = turn.ended_ms.max(updated_ms);
            } else if now_ms - turn.sent_ms > QUIET_START_MS {
                // The update never started a turn.
                match turn.last.take() {
                    Some(last) => *turn = *last,
                    None => {
                        quiet.remove(key);
                    }
                }
            }
        }
    });
    for agent in agents {
        let key = agent["conversation_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let quiet = !key.is_empty() && quiet(&key, now_ms);
        agent["quiet"] = serde_json::json!(quiet);
        let scheduled = |turn: &Quiet| turn.last.as_deref().unwrap_or(turn).by_schedule();
        if quiet && quiet_turns(|turns| turns.get(&key).is_some_and(scheduled)) {
            agent["quiet_schedule"] = serde_json::json!(true);
        }
        if !quiet && flagged(&key) {
            agent["flagged"] = serde_json::json!(true);
        }
    }
}
