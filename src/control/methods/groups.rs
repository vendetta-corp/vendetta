//! Group chats, a member's side (docs/protocol.md, "Group members"): what a group's keeper asks of
//! the worker that runs a member's agent. A turn is a row of the inbox under its own id, so it is
//! given once however often it is asked for, and what came of it is read from the message log.

#[cfg(test)]
mod tests;

use super::conversation::inbox as giving;
use super::{Control, Method};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_agents::agents::{
    group_members::{self, Membership},
    harness, history, homes, kept,
    message_log::{
        inbox::{self, State},
        turns::{self, Turn},
    },
};
use vendetta_base::enrollment;
use vendetta_people::people::sandboxes::route::groups as sandboxes;
use vendetta_protocol::{
    InputBlockReason, group_prompt, logged_identity, peer_identity, rpc::groups::*,
    sandbox_identity, worker_identity,
};

pub(super) const METHODS: &[Method] = &[
    ("group_member", group_member),
    ("group_turn", group_turn),
    ("group_read", group_read),
];

/// How long an agent rests before a turn without a reply is over: its last words may still be on
/// their way to its transcript. `VENDETTA_TEST_GROUP_SETTLE_MS` in a test.
const SETTLE: Duration = Duration::from_secs(10);
/// How long it rests before a prompt that its transcript does not have may have been lost.
/// `VENDETTA_TEST_GROUP_UNSEEN_MS` in a test.
const UNSEEN: Duration = Duration::from_secs(60);
/// How many turns are followed so at most.
const FOLLOWED: usize = 1024;

vendetta_instance::instance_local! {
    /// Since when the agent of a turn was found at rest, its transcript read, and nothing of the
    /// turn's in it.
    static RESTS: Mutex<HashMap<String, Instant>> = Mutex::default();
}

/// How long the agent of `turn` rested so, `rests` saying whether it does now.
fn rested(turn: &str, rests: bool) -> Duration {
    let mut all = RESTS.lock().unwrap();
    if !rests {
        all.remove(turn);
        return Duration::ZERO;
    }
    if all.len() >= FOLLOWED && !all.contains_key(turn) {
        // Each only waits a little longer.
        all.clear();
    }
    let since = all.entry(turn.to_owned()).or_insert_with(Instant::now);
    since.elapsed()
}

fn text<'a>(agent: &'a Value, field: &str) -> &'a str {
    agent[field].as_str().unwrap_or_default()
}

/// Whether an agent in this permission mode asks the owner before it acts; an unknown mode is not
/// known to.
fn asks(mode: Option<&str>) -> bool {
    matches!(mode, Some("default" | "plan" | "acceptEdits"))
}

/// Where the agent `key` names works, by this worker's word and never its sandbox's; or why that is
/// no group's place.
fn place_of(key: &str) -> Result<Result<Place, NoMember>> {
    match sandbox_identity(key) {
        Some((name, _)) => sandboxes::place(name),
        None => Ok(Ok(Place::Own {})),
    }
}

/// How an agent is, for a turn of it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Standing {
    /// No turn of its runs; only work of its own may, in the background.
    rests: bool,
    waits_for: Option<TurnWait>,
    resets_ms: Option<i64>,
}

impl Standing {
    fn of(agent: &Value) -> Self {
        let waits = |waits_for| Self {
            waits_for: Some(waits_for),
            ..Self::default()
        };
        if agent["question_pending"] == true {
            return waits(TurnWait::Question);
        }
        match text(agent, "state") {
            "approval" => waits(TurnWait::Approval),
            "limited" => Self {
                resets_ms: agent["limit_resets_ms"].as_i64(),
                ..waits(TurnWait::Limit)
            },
            _ if !agent["compacting_ms"].is_null() => waits(TurnWait::Working),
            "running" if !agent["background"].is_object() => waits(TurnWait::Working),
            "running" | "idle" | "input" => Self {
                rests: true,
                ..Self::default()
            },
            _ => waits(TurnWait::NoInput),
        }
    }
}

impl Control {
    /// Refuses all but the keeper of this worker's groups: the coordinator itself while the worker
    /// is joined to it, whose link takes none of these calls from another worker
    /// ([`CALLS`]), else this worker itself. Its name, as a membership has it.
    fn keeper(&self, name: &str) -> Result<Option<String>> {
        let nobody_elses = !self.for_agent && self.person.is_none() && !self.is_sandbox_link();
        if enrollment::enrolled() {
            if nobody_elses
                && self.is_coordinator_link()
                && self.is_linked_owner()
                && let Some(id) = enrollment::enrolled_id()
            {
                return Ok(Some(id));
            }
        } else if nobody_elses
            && self.worker_caller()
            && !self.is_coordinator_link()
            && !self.without_peers
            && !self.sandboxes_only
        {
            return Ok(None);
        }
        bail!("owner_only: {name} is only for the keeper of the group")
    }

    /// Member `no` of `group`, when the caller keeps that and its agent still works in its place.
    fn member(&self, name: &str, agent: &str, group: &str, no: u32) -> Result<Membership> {
        let keeper = self.keeper(name)?;
        let groups = group_members::checked().map_err(anyhow::Error::msg)?;
        let known = groups.of(keeper.as_deref(), group, no);
        let Some(known) = known.filter(|known| {
            // Another conversation of the same process is still its.
            place_name(&known.conversation) == place_name(agent)
        }) else {
            bail!("group_member: this agent is not in the group");
        };
        ensure!(
            place_of(&known.conversation)?.is_ok_and(|place| place == known.place),
            "group_place: this agent does not work in the group's place"
        );
        Ok(known.clone())
    }

    /// The listed agent that runs `conversation`; an error where that is not known.
    fn runs(&mut self, conversation: &str) -> Result<Option<Value>> {
        if conversation.is_empty() || !giving::runs(self, conversation)? {
            return Ok(None);
        }
        let listed = self.listed_by("conversation_key", conversation)?;
        Ok(Some(listed.unwrap_or_default()))
    }

    fn listed_by(&mut self, field: &str, key: &str) -> Result<Option<Value>> {
        let listing = self.call("list_agents", json!({}))?;
        let mut agents = listing["agents"].as_array().into_iter().flatten();
        Ok(agents
            .find(|agent| !key.is_empty() && agent[field] == key)
            .cloned())
    }

    /// The agent `key` names, listed, or of its conversation's last run.
    fn found(&mut self, key: &str) -> Result<Option<Value>> {
        for field in ["conversation_key", "process_key"] {
            if let Some(agent) = self.listed_by(field, key)? {
                return Ok(Some(agent));
            }
        }
        let listing = self.call("list_history", json!({"conversation_key": key}))?;
        let mut entries = listing["entries"].as_array().into_iter().flatten();
        Ok(entries
            .find(|entry| entry["conversation_key"] == key)
            .cloned())
    }

    /// How turn `turn` of `member` stands. `have` are the parts its keeper has.
    fn turn_read(&mut self, member: &Membership, turn: &str, have: &[String]) -> Result<TurnRead> {
        let mut read = TurnRead {
            state: TurnState::Unknown,
            why: None,
            waits_for: None,
            resets_ms: None,
            conversation: member.conversation.clone(),
            replies: Vec::new(),
            more: false,
            own_chat: false,
            closed: false,
        };
        // The agent first: what the log has not read by then, it is asked for again.
        let running = self.runs(&member.conversation)?;
        let Some(found) = turns::find(turn, &member.conversation, have)? else {
            if is_deleted(&member.conversation)? {
                deleted(&mut read);
            }
            return Ok(read);
        };
        ensure!(
            found
                .of
                .as_ref()
                .map_or(found.state == State::Read || found.unnamed, |of| {
                    of.group == member.group && of.no == member.no
                }),
            "group_member: this turn is not the member's"
        );
        let Some(conversation) = found.conversation.clone() else {
            deleted(&mut read);
            return Ok(read);
        };
        let went_on = conversation != member.conversation;
        let agent = match went_on {
            true => self.runs(&conversation)?,
            false => running,
        };
        let standing = agent.as_ref().map(Standing::of);
        match found.state {
            State::Waiting => {
                read.state = TurnState::Waiting;
                read.waits_for = Some(match standing {
                    _ if went_on => TurnWait::Cleared,
                    None => TurnWait::Exited,
                    Some(standing) => {
                        read.resets_ms = standing.resets_ms;
                        // What it waits for else is before it.
                        standing.waits_for.unwrap_or(TurnWait::Working)
                    }
                });
            }
            State::Cancelled => {
                read.state = TurnState::Cancelled;
                read.closed = true;
                read.why = moved(found.why.as_deref()).then_some(TurnEnd::Moved);
            }
            State::Refused => {
                read.state = TurnState::Refused;
                read.closed = true;
                let not_started = inbox::code(InputBlockReason::NotStarted);
                read.why = (found.why == Some(not_started)).then_some(TurnEnd::NotStarted);
            }
            State::MayHaveArrived => read.state = TurnState::MayHaveArrived,
            State::Given | State::Read => {
                came_of(&mut read, turn, &found, standing, went_on, &conversation);
            }
        }
        if let State::Read = found.state {
            read.replies = found.came.replies;
            read.more = found.came.more;
        }
        Ok(read)
    }
}

/// How a turn stands whose prompt was handed over: `standing` is its agent's, none once that runs
/// the conversation no more.
fn came_of(
    read: &mut TurnRead,
    turn: &str,
    found: &Turn,
    standing: Option<Standing>,
    went_on: bool,
    conversation: &str,
) {
    let came = &found.came;
    let left = standing.is_none();
    let standing = standing.unwrap_or(Standing {
        rests: true,
        ..Standing::default()
    });
    // Its state is not known, but its final reply is.
    let rests = standing.rests || came.replied && standing.waits_for == Some(TurnWait::NoInput);
    // An error is no end where the agent waits for its limit to go on.
    let is_read = rests && turns::is_read(conversation);
    if found.state == State::Given {
        read.state = TurnState::Given;
        // Its inbox follows one that its harness has under an id.
        if found.unnamed
            && rested(turn, is_read) >= vendetta_protocol::timer("GROUP_UNSEEN", UNSEEN)
        {
            read.state = TurnState::MayHaveArrived;
        }
        return;
    }
    let settled = || {
        let rested = rested(turn, is_read);
        let settles = vendetta_protocol::timer("GROUP_SETTLE", SETTLE);
        rested >= settles || came.replied && standing.rests && !left && is_read
    };
    read.own_chat = came.own_chat;
    if came.next || settled() {
        rested(turn, false);
        read.state = TurnState::Over;
        read.closed = came.next || left;
        read.why =
            came.end.or(
                (!came.replied && !came.own_chat && left).then_some(match went_on {
                    true => TurnEnd::Cleared,
                    false => TurnEnd::Exited,
                }),
            );
    } else {
        read.state = TurnState::Running;
        read.waits_for = standing
            .waits_for
            .filter(|waits| !matches!(waits, TurnWait::Working | TurnWait::NoInput));
        read.resets_ms = standing.resets_ms;
    }
}

fn deleted(read: &mut TurnRead) {
    read.state = TurnState::Over;
    read.why = Some(TurnEnd::Deleted);
    read.closed = true;
}

fn is_deleted(conversation: &str) -> Result<bool> {
    match logged_identity(conversation) {
        Some((harness, session)) => history::conversation_deleted(harness, session),
        None => Ok(false),
    }
}

/// Whether a message was cancelled as its chat went to another computer.
fn moved(why: Option<&str>) -> bool {
    why.is_some_and(|why| why == inbox::HANDED_ON || why == "moved")
}

/// The sandbox of an agent, none outside one.
fn place_name(key: &str) -> Option<&str> {
    sandbox_identity(key).map(|(name, _)| name)
}

fn group_member(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupMember = serde_json::from_value(arguments)?;
    ensure!(
        worker_identity(&args.agent).is_none() && !args.agent.is_empty(),
        "This agent is on another worker"
    );
    let refused = |reason, place| {
        Ok(serde_json::to_value(MemberState {
            reason: Some(reason),
            place,
            ..MemberState::default()
        })?)
    };
    if peer_identity(&args.agent).is_some() {
        return refused(NoMember::Shared, None);
    }
    let place = match place_of(&args.agent)? {
        Ok(place) => place,
        Err(why) => return refused(why, None),
    };
    if args.join.as_ref().is_some_and(|join| join.place != place) {
        return refused(NoMember::Place, Some(place));
    }
    let Some(agent) = control.found(&args.agent)? else {
        return refused(NoMember::Gone, Some(place));
    };
    let harness = text(&agent, "provider").to_owned();
    let conversation = text(&agent, "conversation_key").to_owned();
    if is_deleted(&conversation)? {
        return refused(NoMember::Gone, Some(place));
    }
    if !harness::capabilities(&harness).transcripts {
        return refused(NoMember::NoTranscripts, Some(place));
    }
    if let Some(join) = args.join {
        homes::ensure_here(&conversation)?;
        let process = text(&agent, "process_key").to_owned();
        let joins = Membership {
            group: join.group,
            no: join.no,
            keeper,
            place: join.place,
            conversation: conversation.clone(),
            process: process.clone(),
        };
        let no = group_members::update(|groups| groups.join(joins))?;
        if no != join.no {
            return Ok(serde_json::to_value(MemberState {
                is: Some(no),
                place: Some(place),
                conversation,
                ..MemberState::default()
            })?);
        }
        // A member stays: it is no longer one that goes once idle.
        let keys = [conversation.clone(), process];
        let keys: Vec<String> = keys.into_iter().filter(|key| !key.is_empty()).collect();
        kept::EPHEMERAL.update(|ephemeral| kept::set(ephemeral, &keys, false))?;
    }
    Ok(serde_json::to_value(MemberState {
        ok: true,
        reason: None,
        is: None,
        place: Some(place),
        name: text(&agent, "title").to_owned(),
        harness,
        asks_first: asks(agent["permission_mode"].as_str()),
        shared_with: sandboxes::shared_with(&args.agent),
        conversation,
    })?)
}

fn group_turn(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: GroupTurn = serde_json::from_value(arguments)?;
    let member = control.member(name, &args.agent, &args.group, args.no)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's id");
    ensure!(
        args.text.len() <= group_prompt::MAX_PROMPT
            && group_prompt::is_whole(&args.turn, &args.text),
        "Not the prompt of this turn"
    );
    let known = control.turn_read(&member, &args.turn, &[])?;
    // Its keeper asks again with the conversation the member has now.
    if known.state != TurnState::Unknown || args.agent != member.conversation {
        return Ok(serde_json::to_value(known)?);
    }
    ensure!(
        logged_identity(&member.conversation).is_some(),
        "This agent has no conversation yet"
    );
    homes::ensure_here(&member.conversation)?;
    let of = inbox::GroupTurn {
        group: args.group,
        no: args.no,
    };
    giving::accept_group(
        control,
        &member.conversation,
        (&args.turn, &args.text),
        of,
        args.starts,
    )?;
    let read = control.turn_read(&member, &args.turn, &[])?;
    Ok(serde_json::to_value(read)?)
}

fn group_read(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: GroupRead = serde_json::from_value(arguments)?;
    let member = control.member(name, &args.agent, &args.group, args.no)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's id");
    let read = control.turn_read(&member, &args.turn, &args.have)?;
    Ok(serde_json::to_value(read)?)
}
