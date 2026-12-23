//! Group chats, a member's side (docs/protocol.md, "Group members"): what a
//! group's keeper asks of the worker that runs a member's agent. A turn is
//! recorded, synced, before its prompt is submitted, and submitted once.

mod stops;
#[cfg(test)]
mod tests;
mod turns;

use super::{
    Control, Duration, HashMap, InputBlockReason, Instant, Method, Result, Value, bail, ensure,
    json, transcripts, uploads,
};
use std::{
    collections::BTreeSet,
    sync::{Condvar, Mutex, PoisonError},
};
use vendetta_agents::agents::{
    group_members::{self, Claimed, Groups, Membership, State, Turn},
    kept, relay,
};
use vendetta_people::people::sandboxes::route::groups as sandboxes;
use vendetta_protocol::{
    group_prompt, now_ms_i64, peer_identity,
    rpc::{control::Done, groups::*},
    sandbox_identity, worker_identity,
};

pub(crate) use stops::start;
pub(super) use turns::sent_again;

pub(super) const METHODS: &[Method] = &[
    ("group_member", group_member),
    ("group_file", group_file),
    ("group_turn_start", group_turn_start),
    ("group_turn_stop", group_turn_stop),
    ("group_leave", group_leave),
];

/// How long another call for the same turn is waited for.
const SAME: Duration = Duration::from_secs(170);

/// Who keeps the group a call is about, as the connection says it.
#[derive(Debug, PartialEq, Eq)]
struct Keeper {
    /// Its worker; none for this one, and in a sandbox for the host.
    id: Option<String>,
    stamp: Option<Stamp>,
}

/// The sandbox an agent works in and its key there; none for this worker's own.
type Sandboxed<'a> = Option<(&'a str, &'a str)>;

impl Keeper {
    /// The group's place, as this worker sees it.
    fn place(&self, place: &Place) -> Place {
        match &self.stamp {
            Some(stamp) => place.clone().passed(&stamp.caller, &stamp.worker),
            None => place.clone(),
        }
    }

    /// Where the agent `key` names works: this worker's word, or the
    /// coordinator's, never its sandbox's. Or why that is no group's place;
    /// an error when that cannot be read.
    fn place_of(&self, key: &str) -> Result<Result<Place, Why>> {
        if let Some((name, _)) = sandbox_identity(key) {
            return sandboxes::place(name);
        }
        Ok(Ok(if self.stamp.as_ref().is_some_and(|stamp| stamp.made) {
            Place::Host { worker: None }
        } else {
            Place::Own {}
        }))
    }

    /// The sandbox whose own worker answers for the agent `key` names, once
    /// its place is `member`'s; or why it is not.
    fn within<'a>(&self, key: &'a str, member: &Member) -> Result<Result<Sandboxed<'a>, Why>> {
        Ok(match self.place_of(key)? {
            Ok(place) if place == self.place(&member.place) => Ok(sandbox_identity(key)),
            Ok(_) => Err(Why::Place),
            Err(why) => Err(why),
        })
    }

    /// The same, for a call that says why in no other way.
    fn placed<'a>(&self, key: &'a str, member: &Member) -> Result<Sandboxed<'a>> {
        self.within(key, member)?.map_err(|_| {
            anyhow::anyhow!("group_place: this agent does not work in the group's place")
        })
    }

    /// The membership a call is about: one this keeper made, in this place,
    /// of an agent in `sandbox` or, with none, of this worker's own.
    fn member<'a>(
        &self,
        groups: &'a Groups,
        member: &Member,
        sandbox: Option<&str>,
    ) -> Option<&'a Membership> {
        groups.member(member).filter(|known| {
            known.keeper == self.id
                && known.place == self.place(&member.place)
                && known.sandbox.as_deref() == sandbox
        })
    }
}

/// Things done one at a time by name, the next waiting its turn.
struct Lanes {
    busy: Mutex<BTreeSet<String>>,
    freed: Condvar,
}

/// One of [`Lanes`], free again when dropped.
struct Lane {
    lanes: &'static Lanes,
    name: String,
}

impl Lanes {
    const fn new() -> Self {
        Self {
            busy: Mutex::new(BTreeSet::new()),
            freed: Condvar::new(),
        }
    }

    fn busy(&self, name: &str) -> bool {
        let busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        busy.contains(name)
    }

    fn enter(&'static self, name: String) -> Result<Lane> {
        let busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        let wait = vendetta_protocol::deadline("GROUP_SAME", SAME);
        let (mut busy, _) = self
            .freed
            .wait_timeout_while(busy, wait, |busy| busy.contains(&name))
            .unwrap_or_else(PoisonError::into_inner);
        if !busy.insert(name.clone()) {
            // Not known what became of it, so never taken for a refusal.
            return Err(
                vendetta_protocol_rt::Uncertain("This turn is still being sent".into()).into(),
            );
        }
        Ok(Lane { lanes: self, name })
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.lanes
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.name);
        self.lanes.freed.notify_all();
    }
}

vendetta_instance::instance_local! {
    static LANES: Lanes = const { Lanes::new() };
}

/// The lane of the calls that start turn `id`.
fn turn_lane(id: &str) -> String {
    format!("turn {id}")
}

/// Whether an agent in this permission mode asks the owner before it acts; an
/// unknown mode is not known to.
fn asks(mode: Option<&str>) -> bool {
    matches!(mode, Some("default" | "plan" | "acceptEdits"))
}

/// A running agent as the listing has it.
fn text<'a>(agent: &'a Value, field: &str) -> &'a str {
    agent[field].as_str().unwrap_or_default()
}

impl Control {
    /// Who asks: the keeper on this worker, the owner's worker the
    /// coordinator stamped, or in a sandbox its host. An agent, a plugin, the
    /// owner's shell, a person's link and a made host are none of these.
    fn keeper(&self, name: &str) -> Result<Keeper> {
        if self.is_coordinator_link() {
            if let Some(stamp) = self.group_stamp.clone().filter(|_| self.is_linked_owner()) {
                return Ok(Keeper {
                    id: Some(stamp.caller.clone()),
                    stamp: Some(stamp),
                });
            }
        } else if self.is_sandbox_link()
            || (self.worker_caller()
                && !self.without_peers
                && !self.sandboxes_only
                && self.person.is_none())
        {
            return Ok(Keeper {
                id: None,
                stamp: None,
            });
        }
        bail!("owner_only: {name} is only for the worker that keeps the group")
    }

    /// The running agent of a conversation, else of a process, as listed now.
    fn running(&mut self, conversation: &str, process: &str) -> Result<Option<Value>> {
        let listing = self.call("list_agents", json!({}))?;
        let agents = listing["agents"].as_array().cloned().unwrap_or_default();
        let named = |field: &str, key: &str| {
            agents
                .iter()
                .find(|agent| !key.is_empty() && agent[field] == key)
                .cloned()
        };
        Ok(named("conversation_key", conversation)
            .or_else(|| named("process_key", conversation))
            .or_else(|| named("process_key", process)))
    }

    /// A conversation's newest record, its agent exited.
    fn exited(&mut self, conversation: &str) -> Result<Option<Value>> {
        let listing = self.call("list_history", json!({"conversation_key": conversation}))?;
        Ok(listing["entries"]
            .as_array()
            .and_then(|entries| entries.first())
            .cloned())
    }

    /// What a keeper learns of one of this worker's own agents, and the agent
    /// as listed, running or exited.
    fn member_state(&mut self, agent: &str) -> Result<(MemberState, Value)> {
        let found = match self.running(agent, "")? {
            Some(agent) => Some(agent),
            None => self.exited(agent)?,
        };
        let Some(agent) = found else {
            let gone = MemberState {
                reason: Some(Why::Gone),
                ..MemberState::default()
            };
            return Ok((gone, Value::Null));
        };
        let provider = text(&agent, "provider").to_owned();
        let reason = if agent["master"] == true {
            Some(Why::Master)
        } else if !vendetta_agents::agents::harness::capabilities(&provider).transcripts {
            Some(Why::NoTranscripts)
        } else {
            None
        };
        let state = MemberState {
            ok: reason.is_none(),
            reason,
            place: None,
            name: text(&agent, "title").to_owned(),
            provider,
            conversation: text(&agent, "conversation_key").to_owned(),
            standing: Standing {
                asks: asks(agent["permission_mode"].as_str()),
                shared_with: Vec::new(),
            },
            cursor: None,
        };
        Ok((state, agent))
    }

    /// Where reading the replies of the conversation of `id` starts now, none
    /// at its start, and whether it has had no prompt yet.
    fn cursor(&mut self, id: &str) -> Result<(Option<String>, bool)> {
        let (provider, session, conversation, hint) = self.message_target(id)?;
        // Its harness writes none before the first prompt, or has not even
        // named the conversation.
        let Some(peek) = transcripts::peek(&provider, &session, hint.as_deref(), None)? else {
            return Ok((None, true));
        };
        let new = peek.messages.is_empty();
        let read = transcripts::read(
            &provider,
            &session,
            &conversation,
            hint.as_deref(),
            None,
            None,
            false,
        )?;
        Ok(((!read.cursor.is_empty()).then_some(read.cursor), new))
    }
}

/// A member's name among this worker's: what its files are kept under.
fn lane(member: &Member) -> String {
    format!("group {}/{}", member.group, member.no)
}

/// Whether an agent may join a group, and with `join`, its joining.
fn group_member(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupMember = serde_json::from_value(arguments)?;
    let refused = |reason, place| {
        Ok(serde_json::to_value(MemberState {
            reason: Some(reason),
            place,
            ..MemberState::default()
        })?)
    };
    if peer_identity(&args.agent).is_some() {
        return refused(Why::Shared, None);
    }
    ensure!(
        worker_identity(&args.agent).is_none() && !args.agent.is_empty(),
        "This agent is on another worker"
    );
    let place = match keeper.place_of(&args.agent)? {
        Ok(place) => place,
        Err(why) => return refused(why, None),
    };
    if let Some(join) = &args.join
        && keeper.place(&join.place) != place
    {
        return refused(Why::Place, Some(place));
    }
    let membership = |state: &MemberState, process: String| Membership {
        group: args
            .join
            .as_ref()
            .map_or_else(String::new, |join| join.group.clone()),
        no: args.join.as_ref().map_or(0, |join| join.no),
        keeper: keeper.id.clone(),
        place: place.clone(),
        sandbox: None,
        conversation: state.conversation.clone(),
        process,
        before: Vec::new(),
    };
    let mut state = if let Some((sandbox, inner)) = sandbox_identity(&args.agent) {
        let within = GroupMember {
            agent: inner.to_owned(),
            join: args.join.as_ref().map(within),
        };
        let mut state = if args.join.is_some() {
            let kept = Membership {
                sandbox: Some(sandbox.to_owned()),
                conversation: args.agent.clone(),
                ..membership(&MemberState::default(), String::new())
            };
            sandboxes::join(sandbox, kept, &within)?
        } else {
            serde_json::from_value(sandboxes::call(sandbox, name, &within)?)?
        };
        state.standing.shared_with = sandboxes::shared_with(&args.agent);
        state
    } else {
        let (mut state, agent) = control.member_state(&args.agent)?;
        if state.ok && args.join.is_some() {
            let process = text(&agent, "process_key").to_owned();
            state.cursor = control.cursor(text(&agent, "id"))?.0;
            let joins = membership(&state, process.clone());
            group_members::update(|groups| groups.join(joins))?;
            // A member stays: it is no longer one that goes once idle.
            let keys = [state.conversation.clone(), process];
            let keys: Vec<String> = keys.into_iter().filter(|key| !key.is_empty()).collect();
            kept::EPHEMERAL.update(|ephemeral| kept::set(ephemeral, &keys, false))?;
        }
        state
    };
    state.place = Some(place);
    Ok(serde_json::to_value(state)?)
}

/// A member as its sandbox's own worker is told of it: there, every agent is
/// its own, and which sandbox it is the host has checked.
fn within(member: &Member) -> Member {
    Member {
        place: Place::Own {},
        ..member.clone()
    }
}

fn group_file(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupFile = serde_json::from_value(arguments)?;
    let sandboxed = keeper.placed(&args.agent, &args.member)?;
    let groups = group_members::checked().map_err(anyhow::Error::msg)?;
    ensure!(
        keeper
            .member(&groups, &args.member, sandboxed.map(|(name, _)| name))
            .is_some(),
        "group_member: this agent is not in the group"
    );
    if let Some((sandbox, inner)) = sandboxed {
        let within = GroupFile {
            agent: inner.to_owned(),
            member: within(&args.member),
            ..args
        };
        return sandboxes::call(sandbox, name, &within);
    }
    Ok(serde_json::to_value(uploads::stage_for_group(
        &args,
        &lane(&args.member),
    )?)?)
}

fn group_turn_start(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupTurnStart = serde_json::from_value(arguments)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's ID");
    let prompt = args.text.as_deref();
    let prompt = prompt
        .map(|text| turns::Prompt::of(&args.turn, text))
        .transpose()?;
    // The same call twice at once, or one that asks what became of it: the
    // second gets the first's answer.
    let _turn = LANES.instance_value().enter(turn_lane(&args.turn))?;
    let started = match keeper.within(&args.agent, &args.member)? {
        Err(why) => group_members::refuse(&args, TurnStarted::refused(why))?,
        Ok(None) => control.start_turn(&keeper, &args, prompt)?,
        Ok(Some((sandbox, inner))) => {
            let within = GroupTurnStart {
                agent: inner.to_owned(),
                member: within(&args.member),
                ..args.clone()
            };
            let groups = group_members::checked().map_err(anyhow::Error::msg)?;
            let member = keeper.member(&groups, &args.member, Some(sandbox));
            let mut started = sandboxes::start_turn(sandbox, &args, &within, member.is_some())?;
            started.standing.shared_with = sandboxes::shared_with(&args.agent);
            started
        }
    };
    Ok(serde_json::to_value(started)?)
}

fn group_turn_stop(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupTurnStop = serde_json::from_value(arguments)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's ID");
    let sandboxed = keeper.placed(&args.agent, &args.member)?;
    let (claimed, stopping) = group_members::update(|groups| {
        // Not seen yet: it never starts, however late its call comes.
        let claimed = groups.claim(Turn {
            stopped: true,
            answer: Some(TurnStarted::refused(Why::Stopped)),
            ..Turn::new(&args.turn, &args.member, State::Rejected)
        })?;
        let mut stopping = None;
        if let Some(turn) = groups.turn_mut(&args.turn)
            && turn.state != State::Rejected
        {
            turn.stopped = true;
            turn.stopping = turn.latest.is_some();
            stopping = turn.stopping.then(|| turn.clone());
        }
        Ok((claimed, stopping))
    })?;
    // One the host passed on is its sandbox's to stop.
    if let (Some((sandbox, inner)), Claimed::Known(turn)) = (sandboxed, &claimed)
        && turn.state != State::Rejected
    {
        let within = GroupTurnStop {
            agent: inner.to_owned(),
            member: within(&args.member),
            turn: args.turn,
        };
        return sandboxes::call(sandbox, name, &within);
    }
    let over = match &stopping {
        None => true,
        // On its way: stopped once it is there, if not by its own call.
        Some(turn) if stops::submits(turn) => {
            control.watch_stops();
            false
        }
        Some(turn) => control.carry_out_stop(turn),
    };
    Ok(serde_json::to_value(TurnStopped { over })?)
}

fn group_leave(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupLeave = serde_json::from_value(arguments)?;
    let ends = |member: &Membership| {
        member.keeper == keeper.id
            && match (&args.gone, &args.kept) {
                (Some(gone), None) => member.group == gone.group && member.no == gone.no,
                (None, Some(kept)) => !kept
                    .iter()
                    .any(|kept| kept.group == member.group && kept.no == member.no),
                _ => false,
            }
    };
    ensure!(
        args.gone.is_some() != args.kept.is_some(),
        "group_leave names one member, or all that are kept"
    );
    end_memberships(ends)?;
    Ok(serde_json::to_value(Done {})?)
}

/// Ends the memberships whose groups a worker that is `lost` keeps.
pub(crate) fn end_keepers(lost: impl Fn(&str) -> bool) -> Result<()> {
    let gone = |member: &Membership| member.keeper.as_deref().is_some_and(&lost);
    if group_members::checked()
        .map_err(anyhow::Error::msg)?
        .members
        .iter()
        .any(gone)
    {
        end_memberships(gone)?;
    }
    Ok(())
}

/// Ends the memberships `gone` says; the sandboxes they were in are told, one
/// out of reach once it is linked again.
fn end_memberships(gone: impl Fn(&Membership) -> bool) -> Result<()> {
    let within: BTreeSet<String> = group_members::current()
        .members
        .iter()
        .filter(|member| gone(member))
        .filter_map(|member| member.sandbox.clone())
        .collect();
    group_members::update(|groups| {
        groups.leave(&gone);
        Ok(())
    })?;
    relay::members_left();
    for sandbox in within {
        sandboxes::changed(&sandbox);
    }
    Ok(())
}
