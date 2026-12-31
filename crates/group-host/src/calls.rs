//! A keeper's calls on the wire (docs/dev/plans/groups.md, "The calls between the two halves"), and
//! what an answer says. Whatever is not understood is no answer: the call is made again later.

use serde_json::Value;
use vendetta_groups::{Answer, Call, NoMember, Place, Starts, TurnRead, TurnReply, What, Words};
use vendetta_protocol::rpc::{Request, groups as wire};

/// A place as the worker that runs the agent says it.
pub(crate) fn wire_place(place: &Place) -> wire::Place {
    match place {
        Place::Own {} | Place::Host { .. } => wire::Place::Own {},
        Place::Sandbox {
            name, created_ms, ..
        } => wire::Place::Sandbox {
            name: name.clone(),
            created_ms: *created_ms,
        },
    }
}

/// A call of `group` as its method and arguments.
pub(crate) fn request(group: &str, call: &Call) -> (&'static str, Value) {
    let (agent, group, no) = (call.agent.clone(), group.to_owned(), call.no);
    match &call.what {
        What::Join { place } => {
            let place = wire_place(place);
            let join = Some(wire::Join { group, no, place });
            typed(&wire::GroupMember { agent, join })
        }
        What::Leave => typed(&wire::GroupLeave { group, no }),
        What::Turn { turn, asks, starts } => typed(&wire::GroupTurn {
            agent,
            group,
            no,
            turn: turn.clone(),
            text: asks.text(),
            files: (asks.prompt.entries.iter())
                .flat_map(|entry| entry.files.iter().cloned())
                .collect(),
            starts: *starts != Starts::No,
            unless_paused: *starts == Starts::UnlessPaused,
        }),
        What::Read { turn, have } => typed(&wire::GroupRead {
            agent,
            group,
            no,
            turn: turn.clone(),
            have: have.clone(),
        }),
        What::Stop { turn, only_waiting } => typed(&wire::GroupStop {
            agent,
            group,
            no,
            turn: turn.clone(),
            only_waiting: *only_waiting,
        }),
    }
}

pub(crate) fn typed<R: Request>(request: &R) -> (&'static str, Value) {
    let params = serde_json::to_value(request).expect("a group's call is plain JSON");
    (R::METHOD, params)
}

/// What came of `call`: an answer, or the text of an error.
pub(crate) fn answer(call: &Call, came: Result<Value, String>) -> Answer {
    let came = match came {
        Ok(came) => came,
        // Refusals of the member itself; any other says nothing of it.
        Err(said) if said.starts_with("group_member:") => return Answer::NotMember,
        Err(said) if said.starts_with("group_place:") => return Answer::Refused(NoMember::Place),
        Err(_) => return Answer::Nothing,
    };
    match &call.what {
        What::Join { .. } => match serde_json::from_value::<wire::MemberState>(came) {
            Ok(wire::MemberState { is: Some(no), .. }) => Answer::IsMember(no),
            Ok(state) if state.ok => Answer::Joined {
                conversation: state.conversation,
            },
            Ok(wire::MemberState {
                reason: Some(why), ..
            }) => Answer::Refused(no_member(why)),
            _ => Answer::Nothing,
        },
        What::Leave => Answer::Left,
        What::Turn { .. } | What::Read { .. } => match serde_json::from_value(came) {
            Ok(read) => Answer::Turn(turn(read)),
            Err(_) => Answer::Nothing,
        },
        What::Stop { .. } => match serde_json::from_value::<wire::TurnStopped>(came) {
            Ok(stopped) => Answer::Stop(stopped.state),
            Err(_) => Answer::Nothing,
        },
    }
}

pub(crate) fn no_member(why: wire::NoMember) -> NoMember {
    match why {
        wire::NoMember::Shared => NoMember::Shared,
        wire::NoMember::Gone => NoMember::Gone,
        wire::NoMember::NoTranscripts => NoMember::NoTranscripts,
        wire::NoMember::Place => NoMember::Place,
    }
}

fn turn(read: wire::TurnRead) -> TurnRead {
    let replies = read.replies.into_iter().map(|reply| TurnReply {
        part: reply.part,
        at_ms: reply.at_ms,
        text: Words(reply.text),
        cut: reply.cut,
        files: reply.files,
    });
    TurnRead {
        state: read.state,
        why: read.why,
        waits_for: read.waits_for,
        resets_ms: read.resets_ms,
        conversation: read.conversation,
        replies: replies.collect(),
        more: read.more,
        own_chat: read.own_chat,
        closed: read.closed,
    }
}
