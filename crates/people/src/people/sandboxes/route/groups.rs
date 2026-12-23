//! Group members in sandboxes: the host says which sandbox a member works in
//! and who reads it, and keeps which members each has; the sandbox's own
//! worker keeps their turns. Nothing here is wrapped: a group's calls name
//! the sandbox's own keys.

use super::super::{
    link::{self, Link},
    projects::{self, Origin},
};
use super::timeout;
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;
use vendetta_agents::agents::{
    bindings::{self, Claim},
    group_members::{self, Claimed, Groups, Membership, State, Turn},
};
use vendetta_protocol::{
    SandboxState,
    rpc::groups::{
        GroupMember, GroupTurnStart, Kept, MemberState, Place, Resume, TurnStarted, Why,
    },
};

/// Sandbox `name` as a group's place: its record here, so one made again
/// under its name is another. An attached one is its own host's to say. Why
/// it is none, or an error when its record cannot be read.
pub fn place(name: &str) -> Result<Result<Place, Why>> {
    let projects = projects::read(&vendetta_protocol_rt::state_directory())?;
    let Some(entry) = projects.get(name) else {
        return Ok(Err(Why::Gone));
    };
    if entry.origin == Origin::Attached {
        return Ok(Err(Why::Place));
    }
    Ok(Ok(Place::Sandbox {
        worker: None,
        name: name.to_owned(),
        created_ms: entry.created_ms,
    }))
}

/// The people who read `agent`'s chat, a sandbox's agent by its key here.
pub fn shared_with(agent: &str) -> Vec<String> {
    crate::people::peers::shares::current()
        .given(&[agent])
        .into_iter()
        .map(|share| share.person.clone())
        .collect()
}

fn linked(name: &str) -> Result<Arc<Link>> {
    let links = link::links().context("sandbox_unavailable: no sandbox is linked")?;
    super::link(&links, name)
}

/// A group's call, on sandbox `name`'s own worker.
pub fn call(name: &str, method: &str, args: &impl Serialize) -> Result<Value> {
    let link = linked(name)?;
    on(&link, method, args)
}

fn on(link: &Link, method: &str, args: &impl Serialize) -> Result<Value> {
    let args = serde_json::to_value(args)?;
    let within = timeout(method, &args);
    link.call(method, args, within)
}

/// Sandbox `name`'s agent joins a group: `membership` is kept here first, so
/// one its worker took is never unknown to the host.
pub fn join(name: &str, membership: Membership, args: &GroupMember) -> Result<MemberState> {
    let link = linked(name)?;
    let _joining = link.joining_group();
    let (group, no) = (membership.group.clone(), membership.no);
    group_members::update(|groups| groups.join(membership))?;
    let state = on(&link, "group_member", args)
        .and_then(|state| Ok(serde_json::from_value::<MemberState>(state)?));
    // One that may have joined stays, until its keeper says otherwise.
    let refused = match &state {
        Ok(state) => !state.ok,
        Err(error) => !vendetta_protocol_rt::uncertain(error),
    };
    if refused {
        group_members::update(|groups| {
            Ok(groups.leave(|member| member.group == group && member.no == no))
        })?;
        link.mark_group_members();
    }
    state
}

/// Starts a turn of sandbox `name`'s agent on the sandbox's own worker, or
/// asks that what became of it: it alone answers for one it may have. `args`
/// is the keeper's call, `within` the same for that worker; `member`: the
/// host has the agent in the group.
pub fn start_turn(
    name: &str,
    args: &GroupTurnStart,
    within: &GroupTurnStart,
    member: bool,
) -> Result<TurnStarted> {
    let links = link::links().context("sandbox_unavailable: no sandbox is linked")?;
    let link = super::link(&links, name)?;
    turn_on(&link, args, within, member, || {
        // Placement rules on the sandbox, for its harness.
        if let Some(provider) = vendetta_protocol::key_provider(&within.agent) {
            crate::people::above::above().check_start(name, provider, None)?;
        }
        links.start_sandbox(name).map(drop)
    })
}

/// [`start_turn`] on `link`'s sandbox, which `start` starts. The host notes
/// a turn before it passes it on, so one it has no note of was never sent.
pub(in crate::people::sandboxes) fn turn_on(
    link: &Link,
    args: &GroupTurnStart,
    within: &GroupTurnStart,
    member: bool,
    start: impl FnOnce() -> Result<()>,
) -> Result<TurnStarted> {
    let groups = group_members::checked().map_err(anyhow::Error::msg)?;
    let known = groups.turn(&args.turn);
    if let Some(turn) = known {
        let answer = turn.answered(&args.member)?;
        if turn.state == State::Rejected {
            return Ok(answer);
        }
    }
    if known.is_some() || args.text.is_none() {
        let asks = GroupTurnStart {
            conversation: String::new(),
            text: None,
            files: Vec::new(),
            resume: None,
            ..within.clone()
        };
        let answer = serde_json::from_value(on(link, "group_turn_start", &asks)?)?;
        settle(&args.turn, &answer);
        return Ok(answer);
    }
    if !member {
        return group_members::refuse(args, TurnStarted::refused(Why::NotMember));
    }
    let Start { claim, resume } = match startable(link, args, within, start)? {
        Ok(start) => start,
        Err(why) => return group_members::refuse(args, TurnStarted::refused(why)),
    };
    let undo = |claim: Option<Claim>| {
        if let Some(Err(error)) = claim.map(Claim::undo) {
            eprintln!("Group turns: a start is still held: {error:#}");
        }
    };
    let noted = group_members::update(|groups| {
        groups.claim(Turn::new(&args.turn, &args.member, State::Sending))
    });
    match noted {
        Ok(Claimed::New) => {}
        // Stopped while its sandbox started.
        Ok(Claimed::Known(turn)) => {
            undo(claim);
            return turn.answered(&args.member);
        }
        Err(error) => {
            undo(claim);
            return Err(error);
        }
    }
    let within = GroupTurnStart {
        resume,
        ..within.clone()
    };
    let sent = on(link, "group_turn_start", &within).and_then(|answer| {
        serde_json::from_value::<TurnStarted>(answer).map_err(|error| {
            vendetta_protocol_rt::Uncertain(format!("Unreadable answer: {error}")).into()
        })
    });
    match &sent {
        Ok(answer) => {
            settle(&args.turn, answer);
            if answer.reason.is_some_and(started_nothing) {
                undo(claim);
            }
        }
        // It may have the turn, and may have started its agent.
        Err(error) if vendetta_protocol_rt::uncertain(error) => {
            if let Some(claim) = claim {
                let _ = claim.settle(Some(format!(
                    "a group's turn may have started it ({error:#})"
                )));
            }
        }
        // It has not: what is asked again under this ID is sent then, unless
        // it was stopped meanwhile.
        Err(_) => {
            undo(claim);
            group_members::update(|groups| {
                if groups.turn(&args.turn).is_some_and(|turn| turn.stopped) {
                    reject(groups, &args.turn, TurnStarted::refused(Why::Stopped));
                } else {
                    groups.turns.retain(|turn| turn.id != args.turn);
                }
                Ok(())
            })?;
        }
    }
    sent
}

/// Whether a turn refused for `why` started no agent.
const fn started_nothing(why: Why) -> bool {
    matches!(
        why,
        Why::Exited | Why::Gone | Why::NotMember | Why::Stopped | Why::Unsent
    )
}

/// What a turn may be sent with.
struct Start {
    /// The start this claimed of an agent a project file of the host's declares.
    claim: Option<Claim>,
    /// Who lets the sandbox's worker start its agent.
    resume: Option<Resume>,
}

/// Whether the agent `args` is for may take a turn, and how; or why not. The host keeps those agents' pauses, of
/// which the sandbox knows nothing: it starts one only once claimed here.
fn startable(
    link: &Link,
    args: &GroupTurnStart,
    within: &GroupTurnStart,
    start: impl FnOnce() -> Result<()>,
) -> Result<Result<Start, Why>> {
    let stopped = link.known().state == Some(SandboxState::Stopped);
    let keys = [args.agent.as_str()];
    let declared = bindings::managed(&keys)?;
    if !stopped && runs(link, &within.agent)? {
        let resume = args.resume.filter(|_| declared.is_none());
        return Ok(Ok(Start {
            claim: None,
            resume,
        }));
    }
    if let Some(declared) = &declared {
        if declared.starting.is_some() {
            return Ok(Err(Why::Starting));
        }
        if declared.refuses(args.resume) == Some(Why::Paused) {
            return Ok(Err(Why::Paused));
        }
    }
    if stopped {
        if args.resume.is_none() {
            return Ok(Err(Why::Exited));
        }
        if let Err(error) = start() {
            eprintln!("Group turns: a member's sandbox did not start: {error:#}");
            return Ok(Err(Why::Exited));
        }
    }
    // Its own worker knows whether it is started already.
    if declared.is_none() {
        return Ok(Ok(Start {
            claim: None,
            resume: args.resume,
        }));
    }
    let claimed = bindings::claim_start(&keys, args.resume)?;
    Ok(claimed.map(|claim| Start {
        claim,
        resume: args.resume,
    }))
}

/// Whether the sandbox's agent `key` names runs, by its own worker's word.
fn runs(link: &Link, key: &str) -> Result<bool> {
    Ok(!on(link, "agent_known", &json!({"key": key}))?["agent"].is_null())
}

/// Turn `id` is refused for good, answered with `answer`.
fn reject(groups: &mut Groups, id: &str, answer: TurnStarted) {
    if let Some(turn) = groups.turn_mut(id) {
        turn.state = State::Rejected;
        turn.answer = Some(answer);
    }
}

/// A turn its sandbox refused for good is known here too, and kept no longer
/// than any other nothing was sent for.
fn settle(turn: &str, answer: &TurnStarted) {
    if !answer.rejected {
        return;
    }
    let saved = group_members::update(|groups| {
        reject(groups, turn, answer.clone());
        Ok(())
    });
    if let Err(error) = saved {
        eprintln!("Group turns: {error:#}");
    }
}

/// The members sandbox `name` has, as the host holds them.
pub(in crate::people::sandboxes) fn kept(name: &str) -> Vec<Kept> {
    group_members::current()
        .members
        .iter()
        .filter(|member| member.sandbox.as_deref() == Some(name))
        .map(|member| Kept {
            group: member.group.clone(),
            no: member.no,
        })
        .collect()
}

/// Sandbox `name`'s worker is told which members it still has, once its link
/// is up.
pub fn changed(name: &str) {
    if let Ok(link) = linked(name) {
        link.mark_group_members();
    }
}
