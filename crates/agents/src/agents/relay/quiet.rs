//! Quiet-turn tracking for manager team updates, quiet schedules, and turns
//! a group chat started.

use crate::agents::group_members;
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
    /// When a listing first showed it over, by the worker's clock.
    ended_seen_ms: i64,
    by: By,
}

impl Quiet {
    fn new(sent_ms: i64, by: By) -> Self {
        Self {
            sent_ms,
            ran: false,
            ended: false,
            ended_ms: 0,
            started_ms: None,
            ended_seen_ms: 0,
            by,
        }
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

/// The groups' turns still quiet when this worker started.
fn recorded() -> Turns {
    let groups = group_members::current();
    let turns = groups.turns.iter().filter(|turn| turn.quiet).map(|turn| {
        (
            turn.conversation.clone(),
            Quiet {
                ran: turn.state == group_members::State::Taken,
                started_ms: turn.started_ms,
                ..Quiet::new(turn.at_ms, By::Group(turn.id.clone()))
            },
        )
    });
    turns.collect()
}

/// Each group turn in `turns`, and when it started.
fn groups_of(turns: &Turns) -> HashMap<String, Option<i64>> {
    let group = |turn: &Quiet| match &turn.by {
        By::Group(id) => Some((id.clone(), turn.started_ms)),
        By::Update | By::Schedule(_) => None,
    };
    turns.values().filter_map(group).collect()
}

/// Writes what changed of the groups' turns to their records.
fn record(before: &HashMap<String, Option<i64>>, now: &HashMap<String, Option<i64>>) {
    let saved = group_members::update(|groups| {
        for id in before.keys().filter(|id| !now.contains_key(*id)) {
            if let Some(turn) = groups.turn_mut(id) {
                turn.quiet = false;
            }
        }
        for (id, started_ms) in now {
            if let Some(turn) = groups.turn_mut(id) {
                turn.started_ms = started_ms.or(turn.started_ms);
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

/// Group turn `turn`, whose record says so ([`group_members::Groups::quiet`]),
/// is about to go to `agent`: the turn it starts is quiet in its own chat.
pub fn begin_group_quiet(agent: &str, now_ms: i64, turn: &str) {
    begin(agent, now_ms, By::Group(turn.to_owned()));
}

fn begin(agent: &str, now_ms: i64, by: By) {
    quiet_turns(|quiet| quiet.insert(agent.to_owned(), Quiet::new(now_ms, by)));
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
/// `by` what started the turn, a quiet schedule or a group's turn.
pub fn prompted(agent: &str, by: Option<&By>) {
    quiet_turns(|quiet| {
        let own = quiet
            .get(agent)
            .zip(by)
            .is_some_and(|(turn, by)| turn.by == *by && *by != By::Update);
        if !own {
            quiet.remove(agent);
        }
    });
}

/// A quiet schedule's prompt did not go out: its mark is undone, and any
/// other quiet turn of `agent` is left as it was.
pub fn end_scheduled_quiet(agent: &str) {
    quiet_turns(|quiet| {
        if quiet
            .get(agent)
            .is_some_and(|turn| matches!(turn.by, By::Schedule(_)))
        {
            quiet.remove(agent);
        }
    });
}

/// `agent`'s turn is not quiet: the update did not go out, someone else
/// prompted it, or it was flagged.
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
        turn => turn.is_some(),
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
    quiet_turns(|quiet| {
        quiet.retain(|_, turn| match &turn.by {
            By::Group(id) => stays(id),
            By::Update | By::Schedule(_) => true,
        });
    });
}

/// Whether `agent`'s current or latest turn is a group's: its managers hear
/// nothing of it.
pub fn group_turn(agent: &str, now_ms: i64) -> bool {
    quiet(agent, now_ms)
        && quiet_turns(|quiet| {
            quiet
                .get(agent)
                .is_some_and(|turn| matches!(turn.by, By::Group(_)))
        })
}

/// Whether group turn `turn` still runs, or is about to: no later prompt's
/// turn took its place, and no listing showed it over.
pub fn runs_group_turn(agent: &str, turn: &str) -> bool {
    quiet_turns(|quiet| {
        quiet
            .get(agent)
            .is_some_and(|now| !now.ended && now.by == By::Group(turn.to_owned()))
    })
}

/// Flags the caller's quiet turn as needing the owner, while it runs: its
/// reply alerts as any does. False when no quiet turn of `agent` runs, or a
/// group's does, whose replies alert there.
pub fn flag(agent: &str) -> bool {
    quiet_turns(|quiet| match quiet.get(agent) {
        Some(turn) if !turn.ended && !matches!(turn.by, By::Group(_)) => {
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

/// Follows each quiet turn through a full `list_agents` listing, and marks
/// every entry `quiet`: true from the update's sending until the agent's next
/// turn starts, unless flagged or prompted by another.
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
            if turn.ended && now_ms < turn.ended_seen_ms {
                // The clock stepped back: count from now.
                turn.ended_seen_ms = now_ms;
            }
            if turn.ended && now_ms - turn.ended_seen_ms > QUIET_START_MS {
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
            } else if turn.ran || changed {
                if !turn.ended {
                    turn.ended_seen_ms = now_ms;
                }
                turn.ended = true;
                turn.ended_ms = turn.ended_ms.max(updated_ms);
            } else if now_ms - turn.sent_ms > QUIET_START_MS {
                // The update never started a turn.
                quiet.remove(key);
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
        let by = quiet_turns(|turns| turns.get(&key).map(|turn| turn.by.clone()));
        match by.filter(|_| quiet) {
            Some(By::Schedule(_)) => agent["quiet_schedule"] = serde_json::json!(true),
            Some(By::Group(id)) => {
                if let Some(turn) = group_members::current().turn(&id) {
                    agent["group_turn"] = serde_json::json!(ListedTurn {
                        group: turn.group.clone(),
                        no: turn.no,
                        turn: id,
                    });
                }
            }
            Some(By::Update) | None => {}
        }
    }
}
