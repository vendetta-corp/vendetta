//! A group as the owner's apps are told it.

use vendetta_groups::{Ask, AskState, Cancelled, Group, Keeper, MemberIs, Turn, TurnIs};
use vendetta_protocol::rpc::group_chats::{
    AskEnd, AskIs, GroupAsk, GroupChat, GroupMemberIs, GroupPersonIn,
};

/// Of how many of the newest messages it is told whom they asked, though that is over.
const NEWEST: i64 = 100;

pub(crate) fn view(keeper: &Keeper) -> GroupChat {
    let group = keeper.group();
    let members = group.members.iter().map(|member| {
        let turn = group.open_turn(member.no);
        let held_up = turn.and_then(|turn| keeper.waits_for(&turn.id));
        GroupMemberIs {
            no: member.no,
            name: member.name.clone(),
            agent: member.agent.clone(),
            harness: member.harness.clone(),
            left: matches!(member.is, MemberIs::Leaving | MemberIs::Left),
            busy: member.is_in() && group.waits_on(member.no) && member.is == MemberIs::In,
            waits_for: held_up.map(|(waits_for, _)| waits_for),
            resets_ms: held_up.and_then(|(_, resets_ms)| resets_ms),
        }
    });
    let people = group.people.iter().map(|person| GroupPersonIn {
        no: person.no,
        name: person.name.clone(),
        person: person.is.name.clone(),
        worker: person.is.worker.clone(),
        left: person.left,
    });
    GroupChat {
        id: group.id.clone(),
        title: group.title.clone(),
        created_ms: group.created_ms,
        muted: group.muted,
        place: Some(crate::calls::wire_place(&group.place)),
        out_of_use: None,
        rests: None,
        members: members.collect(),
        people: people.collect(),
        asks: asks(group).collect(),
    }
}

/// Who was asked in the newest messages, and in any older one what is not over.
pub(crate) fn asks(group: &Group) -> impl Iterator<Item = GroupAsk> {
    let asks = group.asks.iter().map(|ask| (ask, turn_of(group, ask)));
    let asks = asks.filter(|(ask, turn)| {
        ask.row > group.taken - NEWEST
            || ask.is_waiting()
            || turn.is_some_and(|turn| turn.is.is_open())
    });
    asks.map(|(ask, turn)| shown(group, ask, turn))
}

fn turn_of<'a>(group: &'a Group, ask: &Ask) -> Option<&'a Turn> {
    ask.turn.as_deref().and_then(|turn| group.turn(turn))
}

fn shown(group: &Group, ask: &Ask, turn: Option<&Turn>) -> GroupAsk {
    let (state, why) = match ask.state {
        AskState::Waiting => (AskIs::Waiting, None),
        AskState::Held => (AskIs::Held, None),
        AskState::Cancelled(why) => (AskIs::Cancelled, Some(cancelled(why))),
        AskState::InTurn => turn.map_or((AskIs::Unanswered, None), came_of),
    };
    let ended = match ask.state {
        AskState::Waiting => false,
        AskState::Held | AskState::Cancelled(_) => true,
        AskState::InTurn => turn.is_none_or(|turn| !turn.is.is_open() && !turn.answered),
    };
    GroupAsk {
        row: ask.row,
        from: ask.from,
        member: ask.member,
        state,
        why,
        again: ended && group.is_agent(ask.member),
    }
}

fn came_of(turn: &Turn) -> (AskIs, Option<AskEnd>) {
    let why = turn.why.map(AskEnd::from);
    match turn.is {
        TurnIs::Made => (AskIs::Waiting, None),
        TurnIs::Given => (AskIs::Given, None),
        _ if turn.answered => (AskIs::Answered, None),
        _ if turn.own_chat => (AskIs::OwnChat, None),
        TurnIs::Over if turn.stopped => (AskIs::Unanswered, Some(AskEnd::Stopped)),
        TurnIs::Over => (AskIs::Unanswered, why),
        TurnIs::Cancelled | TurnIs::Refused => (AskIs::Cancelled, why),
        TurnIs::MayHaveArrived => (AskIs::MayHaveArrived, why),
    }
}

fn cancelled(why: Cancelled) -> AskEnd {
    match why {
        Cancelled::Owner => AskEnd::Owner,
        Cancelled::Author => AskEnd::Author,
        Cancelled::Stopped => AskEnd::Stopped,
        Cancelled::Outdated => AskEnd::Outdated,
        Cancelled::MemberLeft => AskEnd::Left,
        Cancelled::Lost => AskEnd::Lost,
    }
}
