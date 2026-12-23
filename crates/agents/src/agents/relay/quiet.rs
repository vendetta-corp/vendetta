//! Quiet-turn tracking for manager team updates, quiet schedules, and turns
//! a group chat started.

use crate::agents::{
    discovery,
    group_members::{self, Latest},
};
use std::{collections::HashMap, sync::Mutex};
use vendetta_protocol::rpc::groups::ListedTurn;

/// What started a quiet turn. Only its own prompt leaves the turn quiet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum By {
    /// A team update: clients fold its reply into the manager's routine run.
    Update,
    /// The quiet schedule with this ID.
    Schedule(String),
    /// The group turn with this ID: its replies alert in the group.
    Group(String),
    /// Vendetta's own word to go on once a usage limit reset: it starts no
    /// turn of its own, a group's goes on with it.
    Resume,
}

/// A turn that alerts nobody in its own chat, a manager's until it flags it.
/// Kept in the worker's memory: a restart forgets it, so the reply alerts as
/// any does, but for a group's, whose record holds it ([`group_members`]).
#[derive(Clone, Debug)]
struct Quiet {
    /// When the update was sent, in Unix milliseconds.
    sent_ms: i64,
    /// A listing showed the turn running.
    ran: bool,
    /// A listing showed the turn over.
    ended: bool,
    /// The latest `updated_ms` a listing showing it over had.
    ended_ms: i64,
    /// The latest `turn_started_ms` a listing showing it running had.
    started_ms: Option<i64>,
    /// What its harness calls it, once a listing that showed it running knew.
    harness_turn: Option<String>,
    /// When a listing first showed it over, by the worker's clock; 0 when that
    /// was the worker before this one.
    ended_seen_ms: i64,
    by: By,
    /// A group's only: another prompt joined it while it ran. It alerts as any
    /// turn does, and is kept so a Stop knows that it still runs.
    joined: bool,
    /// Whether what runs is this turn.
    told: Told,
    /// The mark it took the place of, the agent's again if its prompt does not
    /// go out.
    before: Option<Box<Quiet>>,
}

/// Whether what runs is the turn of a mark. One worker's listings tell by when
/// it started; the next worker takes a turn it finds running to have started
/// later than it did, so only the harness's id, or the same start, tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    Known,
    /// The mark is a group's, from the worker before, and nothing ran since.
    Restored,
    /// Something runs since, by this worker from that time, and it is not known
    /// yet: it alerts as any turn does, and a Stop waits.
    Unsure(Option<i64>),
}

impl Quiet {
    fn new(sent_ms: i64, by: By) -> Self {
        Self {
            sent_ms,
            ran: false,
            ended: false,
            ended_ms: 0,
            started_ms: None,
            harness_turn: None,
            ended_seen_ms: 0,
            by,
            joined: false,
            told: Told::Known,
            before: None,
        }
    }

    /// The group turn it is.
    fn group(&self) -> Option<&str> {
        match &self.by {
            By::Group(id) => Some(id),
            By::Update | By::Schedule(_) | By::Resume => None,
        }
    }

    const fn unsure(&self) -> bool {
        matches!(self.told, Told::Unsure(_))
    }

    /// What runs answers someone else too, or may: it is nobody's to quiet or
    /// to end.
    const fn shared(&self) -> bool {
        self.joined || self.unsure()
    }

    /// Takes in a listing that shows its agent running since `started_ms`, in
    /// the turn the harness calls `named`. Returns whether that is this turn, or
    /// may be.
    fn runs(&mut self, started_ms: Option<i64>, named: Option<String>) -> bool {
        let same = match (&self.harness_turn, &named) {
            (Some(known), Some(named)) if known != named => return false,
            (Some(_), Some(_)) => true,
            _ => started_ms.is_some() && started_ms == self.started_ms,
        };
        // By one worker's listings a later start is the next turn's.
        let next = |since: Option<i64>| since.is_some() && started_ms > since;
        self.told = match self.told {
            _ if same => Told::Known,
            Told::Known if !next(self.started_ms) => Told::Known,
            Told::Unsure(since) if !next(since) => Told::Unsure(since.max(started_ms)),
            Told::Restored => Told::Unsure(started_ms),
            Told::Known | Told::Unsure(_) => return false,
        };
        if self.told == Told::Known {
            self.started_ms = self.started_ms.filter(|_| !same).or(started_ms);
            self.harness_turn = named.or_else(|| self.harness_turn.take());
        }
        true
    }

    /// Another prompt went to its agent. Returns whether it joined a group's
    /// turn that still runs.
    fn joins(&mut self) -> bool {
        self.joined |= self.group().is_some() && !self.ended;
        self.joined
    }

    /// Over for more than a minute: what completes now, with nothing listed
    /// since, is a later turn.
    fn long_over(&self, now_ms: i64) -> bool {
        self.ended && now_ms - self.ended_seen_ms > QUIET_START_MS
    }

    /// A listing shows it over.
    fn over(&mut self, updated_ms: i64, now_ms: i64) {
        if !self.ended {
            self.ended_seen_ms = now_ms;
        }
        self.ended = true;
        self.ended_ms = self.ended_ms.max(updated_ms);
    }

    /// Takes in how a listing shows its agent. Returns whether the agent's
    /// current or latest turn is still this one.
    fn observe(&mut self, agent: &serde_json::Value, now_ms: i64) -> bool {
        // The clock stepped back: count from now.
        self.sent_ms = self.sent_ms.min(now_ms);
        self.ended_seen_ms = self.ended_seen_ms.min(now_ms);
        let group = self.group().is_some();
        // When the turn that left the background work ended, all that runs now:
        // a group's turn is over with it, and what that work wakes is not its.
        let left_ms = agent["background"]["since_ms"].as_i64().filter(|_| group);
        let running = agent["state"] == "running" && left_ms.is_none();
        let updated_ms = left_ms.or_else(|| agent["updated_ms"].as_i64());
        let updated_ms = updated_ms.unwrap_or(0);
        let turn_started_ms = agent["turn_started_ms"].as_i64();
        let changed = updated_ms > self.sent_ms;
        if group && !changed && !self.ended {
            // From before its prompt: it says nothing of it, or that it never
            // started a turn.
            return self.ran || now_ms - self.sent_ms <= QUIET_START_MS;
        }
        // Its start, when that is not the one known of this turn.
        let later = turn_started_ms.filter(|at| self.started_ms.is_none_or(|bound| *at > bound));
        if self.ended && self.ended_seen_ms == 0 {
            if updated_ms > self.ended_ms {
                // Something ran while no worker looked.
                return false;
            }
            self.ended_seen_ms = now_ms;
        }
        if self.long_over(now_ms) && (running || !group) {
            // Long over: whatever runs now is a later turn, even when its
            // records' times do not say so.
            return false;
        }
        if running && self.ended {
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
            match self.started_ms {
                Some(_) if later.is_some() => return false,
                Some(bound) if turn_started_ms == Some(bound) => {
                    // Still that turn, running again: its end is not yet seen.
                    self.ended = false;
                    self.ended_seen_ms = now_ms;
                }
                Some(_) => {}
                None if updated_ms > self.ended_ms
                    || turn_started_ms.is_some_and(|at| at > self.ended_ms) =>
                {
                    return false;
                }
                None => {}
            }
        } else if running {
            let named = turn_started_ms.and_then(|at| named(agent, at));
            if !self.runs(turn_started_ms, named) {
                return false;
            }
            self.ran = true;
        } else if paused(agent) {
            // An approval or a question holds the turn, never ends it.
        } else if self.ran || changed {
            self.over(updated_ms, now_ms);
        } else if now_ms - self.sent_ms > QUIET_START_MS {
            // The update never started a turn.
            return false;
        }
        !(self.shared() && self.ended)
    }
}

type Turns = HashMap<String, Quiet>;

vendetta_instance::instance_local! {
    static QUIET: Mutex<Option<Turns>> = Mutex::new(None);
}
/// How long an update sent to a manager not running may take to start its turn.
pub(super) const QUIET_START_MS: i64 = 60_000;

fn quiet_turns<T>(change: impl FnOnce(&mut Turns) -> T) -> T {
    let mut quiet = QUIET
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let turns = quiet.get_or_insert_with(recorded);
    let groups = groups_of(turns);
    let result = change(turns);
    let now = groups_of(turns);
    drop(quiet);
    if groups != now {
        record(&groups, &now);
    }
    result
}

/// The groups' turns that were their agents' latest when this worker started.
fn recorded() -> Turns {
    let groups = group_members::current();
    let turns = groups.turns.iter().filter_map(|turn| {
        let latest = turn.latest.as_ref()?;
        let quiet = Quiet {
            ran: turn.state == group_members::State::Taken,
            started_ms: latest.started_ms,
            harness_turn: latest.harness_turn.clone(),
            ended: latest.ended_ms.is_some(),
            ended_ms: latest.ended_ms.unwrap_or(0),
            joined: latest.joined,
            told: if latest.unsure {
                Told::Unsure(None)
            } else {
                Told::Restored
            },
            ..Quiet::new(turn.at_ms, By::Group(turn.id.clone()))
        };
        Some((turn.conversation.clone(), quiet))
    });
    turns.collect()
}

/// Forgets every turn, as a restart does.
#[cfg(test)]
pub(super) fn restarted() {
    *QUIET.lock().unwrap() = None;
}

/// Each group turn in `turns`, and how it stands.
fn groups_of(turns: &Turns) -> HashMap<String, Latest> {
    let latest = |turn: &Quiet| {
        let latest = Latest {
            started_ms: turn.started_ms,
            harness_turn: turn.harness_turn.clone(),
            ended_ms: turn.ended.then_some(turn.ended_ms),
            joined: turn.joined,
            unsure: turn.unsure(),
        };
        Some((turn.group()?.to_owned(), latest))
    };
    turns.values().filter_map(latest).collect()
}

/// Writes what changed of the groups' turns to their records.
fn record(before: &HashMap<String, Latest>, now: &HashMap<String, Latest>) {
    let saved = group_members::update(|groups| {
        for id in before.keys().filter(|id| !now.contains_key(*id)) {
            if let Some(turn) = groups.turn_mut(id) {
                turn.latest = None;
            }
        }
        for (id, latest) in now {
            if let Some(turn) = groups.turn_mut(id) {
                turn.latest = Some(latest.clone());
            }
        }
        Ok(())
    });
    if let Err(error) = saved {
        eprintln!("Group turns: {error:#}");
    }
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
    begin(manager, now_ms, By::Update);
}

/// The prompt of quiet schedule `schedule` is about to go to `agent`: the turn
/// it starts is quiet, and a schedule's, not a team update's.
pub fn begin_scheduled_quiet(agent: &str, now_ms: i64, schedule: &str) {
    begin(agent, now_ms, By::Schedule(schedule.to_owned()));
}

/// Group turn `turn`, whose record says so ([`group_members::Groups::latest`]),
/// is about to go to `agent`: the turn it starts is quiet in its own chat.
pub fn begin_group_quiet(agent: &str, now_ms: i64, turn: &str) {
    begin(agent, now_ms, By::Group(turn.to_owned()));
}

fn begin(agent: &str, now_ms: i64, by: By) {
    quiet_turns(|quiet| {
        let before = quiet.remove(agent).map(|before| {
            Box::new(Quiet {
                before: None,
                ..before
            })
        });
        let turn = Quiet {
            before,
            ..Quiet::new(now_ms, by)
        };
        quiet.insert(agent.to_owned(), turn);
    });
}

/// The prompt of `agent`'s quiet turn that `by` says did not go out: its
/// latest turn is the one before, as quiet as that was.
fn undo(agent: &str, by: impl Fn(&By) -> bool) {
    quiet_turns(|quiet| {
        if quiet
            .get(agent)
            .is_none_or(|turn| turn.ran || !by(&turn.by))
        {
            return;
        }
        if let Some(before) = quiet.remove(agent).and_then(|turn| turn.before) {
            quiet.insert(agent.to_owned(), *before);
        }
    });
}

/// A team update did not go to manager `agent`.
pub fn undo_quiet(agent: &str) {
    undo(agent, |by| *by == By::Update);
}

/// Group turn `turn` did not go to `agent`.
pub fn undo_group_quiet(agent: &str, turn: &str) {
    undo(agent, |by| matches!(by, By::Group(id) if id == turn));
}

/// Quiet turns under process keys go on under the conversations their
/// harnesses named.
pub fn renamed(named: &[(String, String)]) {
    quiet_turns(|quiet| {
        for (process, conversation) in named {
            if let Some(turn) = quiet.remove(process) {
                quiet.entry(conversation.clone()).or_insert(turn);
            }
        }
    });
}

/// Someone prompted `agent`: its turn is no quiet one, unless the prompt is
/// `by` what started the turn, a quiet schedule or a group's turn, or by
/// Vendetta to go on with a group's.
pub fn prompted(agent: &str, by: Option<&By>) {
    quiet_turns(|quiet| {
        let Some(turn) = quiet.get_mut(agent) else {
            return;
        };
        let group = turn.group().is_some();
        if by.is_some_and(|by| turn.by == *by && *by != By::Update) {
            // Its own prompt.
        } else if group && by == Some(&By::Resume) {
            // What is listed later than its limit is it, going on.
            *turn = Quiet {
                ran: true,
                joined: turn.joined,
                told: if turn.unsure() {
                    Told::Unsure(None)
                } else {
                    Told::Known
                },
                ..Quiet::new(turn.sent_ms.max(turn.ended_ms), turn.by.clone())
            };
        } else if !turn.joins() {
            quiet.remove(agent);
        }
    });
}

/// The relay told `agent`, a manager, of its members: a group's turn that runs
/// answers that too, and any other quiet turn stays quiet.
pub fn updated(agent: &str) {
    quiet_turns(|quiet| {
        if let Some(turn) = quiet.get_mut(agent) {
            turn.joins();
        }
    });
}

/// A command of Vendetta's went to `agent`, such as a model change: it asks
/// nothing, so a group's turn goes on, and any other quiet turn is no longer.
pub fn commanded(agent: &str) {
    quiet_turns(|quiet| {
        if quiet.get(agent).is_some_and(|turn| turn.group().is_none()) {
            quiet.remove(agent);
        }
    });
}

/// A quiet schedule's prompt did not go out: its mark is undone, and any
/// other quiet turn of `agent` is left as it was.
pub fn end_scheduled_quiet(agent: &str) {
    undo(agent, |by| matches!(by, By::Schedule(_)));
}

/// `agent`'s next turn is not quiet: someone else prompted it, or it was
/// flagged.
pub fn end_quiet(agent: &str) {
    quiet_turns(|quiet| quiet.remove(agent));
}

/// Whether a turn of `agent`'s that completes at `now_ms` is a quiet one: not
/// one a listing showed over more than a minute ago, so a turn that completes
/// while nothing lists is not taken for it. That one is dropped, as a listing
/// would; a group's stays the latest until a listing shows a later one.
pub fn quiet(agent: &str, now_ms: i64) -> bool {
    quiet_turns(|quiet| match quiet.get(agent) {
        Some(turn) if turn.long_over(now_ms) => {
            if turn.group().is_none() {
                quiet.remove(agent);
            }
            false
        }
        turn => turn.is_some_and(|turn| !turn.shared()),
    })
}

/// Members left their groups: what their turns still say is their own chats'.
pub fn members_left() {
    let groups = group_members::current();
    let stays = |id: &str| {
        groups.turn(id).is_some_and(|turn| {
            let member = |member: &group_members::Membership| {
                member.group == turn.group && member.no == turn.no
            };
            groups.members.iter().any(member)
        })
    };
    quiet_turns(|quiet| quiet.retain(|_, turn| turn.group().is_none_or(stays)));
}

/// Whether a turn of `agent`'s that completes at `now_ms` is a group's: its
/// managers hear nothing of it.
pub fn group_turn(agent: &str, now_ms: i64) -> bool {
    quiet(agent, now_ms)
        && quiet_turns(|quiet| quiet.get(agent).is_some_and(|turn| turn.group().is_some()))
}

/// How a group's turn stands for a Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// It runs, or is about to.
    Runs,
    /// It runs, and answers another prompt too, or what runs may be a later
    /// turn: not a group's to end.
    Shared,
    /// A listing showed it over, but for background work, or a later turn
    /// took its place.
    Over,
}

/// How group turn `turn` of `agent` stands.
pub fn standing(agent: &str, turn: &str) -> Standing {
    quiet_turns(|quiet| match quiet.get(agent) {
        Some(now) if now.ended || now.group() != Some(turn) => Standing::Over,
        Some(now) if now.shared() => Standing::Shared,
        Some(_) => Standing::Runs,
        None => Standing::Over,
    })
}

/// Flags the caller's quiet turn as needing the owner, while it runs: its
/// reply alerts as any does. False when no quiet turn of `agent` runs, or a
/// group's does, whose replies alert there.
pub fn flag(agent: &str) -> bool {
    quiet_turns(|quiet| match quiet.get(agent) {
        Some(turn) if !turn.ended && turn.group().is_none() => {
            quiet.remove(agent);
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

/// What the harness of a listed agent calls the turn it runs since
/// `started_ms`.
fn named(agent: &serde_json::Value, started_ms: i64) -> Option<String> {
    let process = agent["process_key"].as_str()?;
    discovery::running_turn(process, agent["session_id"].as_str()?, started_ms)
}

/// Follows each quiet turn through a full `list_agents` listing, and marks
/// every entry `quiet`: true from the update's sending until the agent's next
/// turn starts, unless flagged or prompted by another.
pub fn observe_quiet(agents: &mut [serde_json::Value], now_ms: i64) {
    let latest: HashMap<String, By> = quiet_turns(|quiet| {
        let mut listed = std::collections::HashSet::new();
        for agent in agents.iter() {
            let Some(key) = agent["conversation_key"].as_str() else {
                continue;
            };
            listed.insert(key);
            if quiet
                .get_mut(key)
                .is_some_and(|turn| !turn.observe(agent, now_ms))
            {
                quiet.remove(key);
            }
        }
        // An agent that exited, or is started again, still has its latest turn.
        quiet.retain(|key, turn| {
            listed.contains(key.as_str()) || turn.group().is_some() && !turn.shared()
        });
        let shown = quiet.iter().filter(|(_, turn)| !turn.shared());
        shown
            .map(|(key, turn)| (key.clone(), turn.by.clone()))
            .collect()
    });
    for agent in agents {
        let by = agent["conversation_key"]
            .as_str()
            .and_then(|key| latest.get(key));
        agent["quiet"] = serde_json::json!(by.is_some());
        match by {
            Some(By::Schedule(_)) => agent["quiet_schedule"] = serde_json::json!(true),
            Some(By::Group(id)) => {
                if let Some(turn) = group_members::current().turn(id) {
                    agent["group_turn"] = serde_json::json!(ListedTurn {
                        group: turn.group.clone(),
                        no: turn.no,
                        turn: id.clone(),
                    });
                }
            }
            Some(By::Update | By::Resume) | None => {}
        }
    }
}
