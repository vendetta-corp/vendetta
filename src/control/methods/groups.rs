//! Group chats, a member's side (docs/protocol.md, "Group members"): what a group's keeper asks of
//! the worker that runs a member's agent. A turn is a row of the inbox under its own id, so it is
//! given once however often it is asked for, and what came of it is read from the message log.

#[cfg(test)]
mod tests;

use super::conversation::{inbox as giving, queue};
use super::{Control, Method};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use vendetta_agents::agents::{
    bindings, group_keeper,
    group_members::{self, Membership},
    harness, history, homes, kept,
    message_log::{
        inbox::{self, State},
        turns::{self, Turn},
    },
    staged,
};
use vendetta_base::enrollment;
use vendetta_people::people::{peers::groups as people, sandboxes::route::groups as sandboxes};
use vendetta_protocol::{
    InputBlockReason, group_prompt, logged_identity, peer_identity,
    rpc::{control::Done, conversation::Interrupted, group_people::GroupPerson, groups::*},
    sandbox_identity, worker_identity,
};

pub(super) const METHODS: &[Method] = &[
    ("group_member", group_member),
    ("group_turn", group_turn),
    ("group_read", group_read),
    ("group_stop", group_stop),
    ("group_file", group_file),
    ("group_leave", group_leave),
    ("group_kept", group_kept),
    ("group_person", group_person),
];

/// How long an agent rests before a turn without a reply is over: its last words may still be on
/// their way to its transcript. `VENDETTA_TEST_GROUP_SETTLE_MS` in a test.
const SETTLE: Duration = Duration::from_secs(10);
/// How long it rests before a prompt that its transcript does not have may have been lost.
/// `VENDETTA_TEST_GROUP_UNSEEN_MS` in a test.
const UNSEEN: Duration = Duration::from_secs(60);
/// How long a stop waits until the log has read what its agent was told last.
/// `VENDETTA_TEST_GROUP_STOP_READS_MS` in a test.
const STOP_READS: Duration = Duration::from_secs(3);
/// How many turns are followed so at most.
const FOLLOWED: usize = 1024;

/// Why a stop is asked for again.
const NOT_BEGUN: &str = "This turn has not begun yet";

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
        let listing = self.call_local("list_agents", json!({}))?;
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
        let listing = self.call_local("list_history", json!({"conversation_key": key}))?;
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
        let whole = turns::is_whole(&member.conversation);
        let found = turns::find(turn, &member.conversation, have)?;
        if found.is_none() && is_deleted(&member.conversation)? {
            deleted(&mut read);
            return Ok(read);
        }
        // Another computer may have given it, also where it was taken back here before the chat went
        // there: its transcript says so.
        let taken_back = |found: &Turn| found.state == State::Cancelled;
        ensure!(
            whole || !found.as_ref().is_none_or(taken_back),
            "group_log: the message log has not read this chat yet"
        );
        let Some(found) = found else {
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
        let mut standing = agent.as_ref().map(Standing::of);
        // It is not gone on with once the limit ends.
        if member.stopped.as_deref() == Some(turn)
            && let Some(limited) = &mut standing
            && limited.waits_for == Some(TurnWait::Limit)
        {
            *limited = Standing {
                rests: true,
                ..Standing::default()
            };
        }
        match found.state {
            State::Waiting => {
                read.state = TurnState::Waiting;
                read.waits_for = match standing {
                    _ if went_on => Some(TurnWait::Cleared),
                    None => Some(TurnWait::Exited),
                    Some(standing) => {
                        read.resets_ms = standing.resets_ms;
                        let is_ours = |waits: &TurnWait| {
                            *waits == TurnWait::Working
                                && turns::is_at(&conversation, &of(member)).unwrap_or(false)
                        };
                        standing.waits_for.filter(|waits| !is_ours(waits))
                    }
                };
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
            if read.state != TurnState::Over {
                // Its harness may still send that back to work, and it is no reply then.
                read.replies
                    .retain(|reply| Some(&reply.part) != found.came.last.as_ref());
            }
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
        rested >= settles || came.replied && !came.links && standing.rests && !left && is_read
    };
    read.own_chat = came.own_chat;
    if came.next || settled() {
        read.state = TurnState::Over;
        queue::ended(conversation, turn);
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

fn of(member: &Membership) -> inbox::GroupTurn {
    inbox::GroupTurn {
        group: member.group.clone(),
        no: member.no,
    }
}

/// The files that were staged for turn `turn`.
fn files_of<'a>(group: &'a str, no: u32, turn: &'a str) -> staged::Turn<'a> {
    staged::Turn { group, no, turn }
}

/// Files are this computer's, and an agent in a sandbox has none of them.
fn takes_files(member: &Membership) -> Result<()> {
    ensure!(
        member.place == Place::Own {},
        "sandbox_unsupported: a member in a sandbox takes no files"
    );
    Ok(())
}

/// Whether `asked` is a conversation that `member` had before the one it is in now.
fn was_before(asked: &Value, member: &Membership) -> bool {
    let (conversation, process) = (text(asked, "conversation_key"), text(asked, "process_key"));
    let last = history::last_conversation(process);
    conversation != member.conversation
        && last.as_deref() != Some(conversation)
        && !process.is_empty()
        && (process == member.process || last.as_deref() == Some(&*member.conversation))
}

/// Refuses what would have an agent take part while groups are switched off here.
fn are_on() -> Result<()> {
    ensure!(
        !group_members::are_off(),
        "group_off: Group chats are switched off on this computer"
    );
    Ok(())
}

fn group_member(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    are_on()?;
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
    let mut agent = control.found(&args.agent)?;
    // The keeper did not hear that it joined, and the member went on to another conversation since.
    if let (Some(join), Some(asked)) = (&args.join, &agent)
        && let Some(known) = group_members::checked()?.of(keeper.as_deref(), &join.group, join.no)
        && was_before(asked, known)
    {
        agent = control.found(&known.conversation)?;
    }
    let Some(agent) = agent else {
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
            stopped: None,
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
    are_on()?;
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
    if !args.files.is_empty() {
        takes_files(&member)?;
        ensure!(
            args.files.iter().all(|file| args.text.contains(&**file)),
            "The prompt of this turn does not name its files"
        );
        ensure!(
            files_of(&args.group, args.no, &args.turn).has(&staged::folder(), &args.files),
            "group_files: a file of this turn is not here: stage them again"
        );
    }
    giving::accept_group(
        control,
        &member.conversation,
        (&args.turn, &args.text),
        of(&member),
        args.files,
        args.starts && !(args.unless_paused && bindings::is_paused(&member.conversation)?),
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

fn group_stop(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: GroupStop = serde_json::from_value(arguments)?;
    let member = control.member(name, &args.agent, &args.group, args.no)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's id");
    let state = control.stop(&member, &args.turn, args.only_waiting)?;
    Ok(serde_json::to_value(TurnStopped { state })?)
}

impl Control {
    fn stop(&mut self, member: &Membership, turn: &str, only_waiting: bool) -> Result<StopState> {
        // One that is given or arrives while this looks is looked at again.
        for _ in 0..5 {
            let read = self.turn_read(member, turn, &[])?;
            match read.state {
                TurnState::Unknown => {
                    let (harness, session) = logged_identity(&member.conversation)
                        .context("This agent has no conversation yet")?;
                    let key = (harness.to_owned(), session.to_owned());
                    if inbox::refuse_for_good(&key, turn, of(member))? {
                        return Ok(StopState::Cancelled);
                    }
                }
                TurnState::Waiting => {
                    if giving::cancel(self, turn)?.is_some_and(|taken| taken.cancelled) {
                        return Ok(StopState::Cancelled);
                    }
                }
                TurnState::Cancelled | TurnState::Refused => return Ok(StopState::Cancelled),
                TurnState::Given | TurnState::Running if !only_waiting => {
                    // One that its harness holds would begin once the turn that runs is over.
                    if read.state == TurnState::Given
                        && giving::cancel(self, turn)?.is_some_and(|taken| taken.cancelled)
                    {
                        return Ok(StopState::Cancelled);
                    }
                    self.interrupt_turn(member, turn, &read)?;
                    return Ok(StopState::Given);
                }
                TurnState::MayHaveArrived if !only_waiting => {
                    note_stopped(member, turn)?;
                    return Ok(StopState::Given);
                }
                _ => return Ok(StopState::Given),
            }
        }
        bail!("This turn is just being given")
    }

    /// Ends `turn` where its agent runs it, and nothing else that agent does.
    fn interrupt_turn(&mut self, member: &Membership, turn: &str, read: &TurnRead) -> Result<()> {
        note_stopped(member, turn)?;
        // The next message waits until this one was ended.
        let _claim = giving::Claim::of_restart(&read.conversation)
            .context("This agent is just being given a message")?;
        let Some(agent) = self.runs(&read.conversation)? else {
            return Ok(());
        };
        let limit = vendetta_protocol::timer("GROUP_STOP_READS", STOP_READS);
        // What the owner typed there last may not be in the log yet.
        ensure!(
            turns::is_read_within(&read.conversation, limit),
            "The log has not read what this agent was told last"
        );
        let Some(last) = turns::last(&read.conversation, turn)? else {
            // What runs is another's, and this one may still come after it.
            let found = turns::find(turn, &read.conversation, &[])?;
            ensure!(found.is_none_or(|found| found.begun), NOT_BEGUN);
            return Ok(());
        };
        // Named to its harness, which knows of what was typed there since.
        let mut ends = json!({"id": agent["id"], "approval": true});
        if let Some(id) = last.id {
            ends["turn"] = json!(id);
        }
        let ended: Interrupted = serde_json::from_value(self.call_local("interrupt_agent", ends)?)?;
        // Looked at again, once the log has what came: not of one that rests, as at a limit.
        let ran = agent["state"] == "running" || agent["state"] == "approval";
        ensure!(
            ended.interrupt_sent
                || ended.reason != Some(InputBlockReason::NotRunning)
                || (!ran && read.state != TurnState::Given),
            match read.state {
                TurnState::Given => NOT_BEGUN,
                _ => "This turn does not run any more, or another runs in its place",
            }
        );
        Ok(())
    }
}

/// Notes the stop of a turn: it is not gone on with once a limit ends.
fn note_stopped(member: &Membership, turn: &str) -> Result<()> {
    group_members::update(|groups| {
        groups.stopped(&member.group, member.no, turn);
        Ok(())
    })
}

fn group_file(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: GroupFile = serde_json::from_value(arguments)?;
    let member = control.member(name, &args.agent, &args.group, args.no)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's id");
    takes_files(&member)?;
    let of = files_of(&args.group, args.no, &args.turn);
    let staged = of.stage(&staged::folder(), &args.file, SystemTime::now())?;
    Ok(serde_json::to_value(staged)?)
}

fn group_leave(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupLeave = serde_json::from_value(arguments)?;
    group_members::leave(keeper.as_deref(), &args.group, args.no)?;
    Ok(serde_json::to_value(Done {})?)
}

/// Who a person of this worker is, for the group they are to be added to.
fn group_person(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.keeper(name)?;
    are_on()?;
    let args: GroupPerson = serde_json::from_value(arguments)?;
    let known = people::known(&args.person)?;
    let known = known.context("group_no_person: There is no such person on this computer")?;
    Ok(serde_json::to_value(known)?)
}

fn group_kept(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupKept = serde_json::from_value(arguments)?;
    // Those of this worker's own that are still on their way to the coordinator are in no list yet.
    let own = match &keeper {
        Some(worker) => group_keeper::not_over(worker)?,
        None => Default::default(),
    };
    let named = |group: &String| args.groups.contains(group);
    group_members::end(|member| {
        member.keeper == keeper && !named(&member.group) && !own.contains_key(&member.group)
    })?;
    // It may have been taken over and deleted since: a later list says so.
    ensure!(
        !own.iter().any(|(group, noted)| *noted && !named(group)),
        "group_failed: A group is being handed over. Try again"
    );
    Ok(serde_json::to_value(Done {})?)
}
