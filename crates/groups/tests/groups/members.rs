//! Who joins, leaves, and is called what.

use crate::{
    desk::Desk,
    workers::{Agent, Is},
};
use vendetta_groups::*;

const ANN: No = 1;
const BOB: No = 2;

#[test]
fn up_to_eight_agents_of_its_place_each_once() {
    let mut desk = Desk::of(&["Ann", "ann", "The owner", "", "a\nb", "Ann", "Vendetta"]);
    let names: Vec<_> = desk.group().agents().map(|one| one.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Ann",
            "ann 2",
            "The owner 2",
            "Agent",
            "a b",
            "Ann 3",
            "Vendetta 2"
        ]
    );
    assert_eq!(desk.add(0, "Zoe"), Err(Refused::AlreadyIn));
    for _ in 0..2 {
        desk.agents.push(Agent::new(desk.agents.len()));
    }
    let place = Place::Host { worker: "w".into() };
    let joining = Joining {
        place,
        ..desk.joining(7, "Zoe")
    };
    assert_eq!(
        desk.keeper.add(&mut desk.disk, joining),
        Err(Refused::OtherPlace)
    );
    assert_eq!(desk.add(7, "Zoe"), Ok(8));
    assert_eq!(desk.add(8, "Yan"), Err(Refused::Full));
}

#[test]
fn one_that_can_be_no_member_leaves_and_says_why() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents.push(Agent::new(1));
    desk.agents[1].shared = true;
    desk.add(1, "Bob").unwrap();
    let n = desk.send("@Bob hello");
    assert_eq!(desk.told(), [(Was::Left, BOB)]);
    let who = desk.disk.rows[n as usize].data.who.clone().unwrap();
    assert_eq!(
        (who.why, who.name.as_str()),
        (Some(NoMember::Shared), "Bob")
    );
    assert_eq!(desk.turn(n, BOB).is, TurnIs::Cancelled);
}

#[test]
fn a_clear_ends_the_turn_and_the_next_reads_the_last_twenty_anew() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann what is the plan?");
    desk.reply(0, "In three steps.");
    for at in 0..21 {
        desk.send(&format!("Note {at}."));
    }
    desk.at(0, Agent::clears);
    assert_eq!(desk.agents[0].given.len(), 1, "nothing is asked again");
    desk.send("@Ann go on");
    desk.restart();
    assert_eq!(desk.told(), [(Was::Cleared, ANN)]);
    assert_eq!(
        desk.group().member(ANN).unwrap().agent,
        desk.agents[0].key()
    );
    let prompt = desk.last_prompt(0);
    assert!(prompt.contains("Note 20.") && prompt.contains("Note 1."));
    assert!(!prompt.contains("Note 0.") && !prompt.contains("three steps"));
    assert!(prompt.contains("\n3 earlier messages are not here.\n"));
    assert!(desk.turn(n, ANN).answered);
    // What it says now is its own again.
    desk.reply(0, "On it.");
    desk.send("@Ann and?");
    assert!(!desk.last_prompt(0).contains("On it."));
}

#[test]
fn a_prompt_for_the_conversation_before_never_reaches_the_next() {
    let mut desk = Desk::of(&["Ann"]);
    desk.send("@Ann one");
    desk.reply(0, "One.");
    // One waits at the worker, and one is still on its way.
    for waits in [true, false] {
        desk.agents[0].is = Is::Busy;
        let given = desk.agents[0].given.len();
        desk.send_only("@Ann two");
        if waits {
            desk.settle();
        }
        desk.agents[0].clears();
        desk.agents[0].is = Is::Resting;
        desk.look();
        assert_eq!(desk.agents[0].given.len(), given + 1);
        assert!(desk.last_prompt(0).contains("  > One."), "read anew");
        desk.at(0, |ann| ann.ends(None));
    }
}

#[test]
fn a_clear_before_the_first_turn_is_told_to_nobody() {
    let mut desk = Desk::of(&["Ann"]);
    desk.at(0, Agent::clears);
    desk.send("@Ann hello");
    assert_eq!(desk.agents[0].given.len(), 1);
    assert_eq!(desk.told(), []);
}

#[test]
fn one_added_again_by_a_conversation_the_group_has_not_heard_of_leaves() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].clears();
    assert_eq!(desk.add(0, "Zoe"), Ok(BOB));
    desk.look();
    assert_eq!(desk.told(), [(Was::Left, BOB)]);
    assert_eq!(desk.agents[0].member(), Some(ANN));
    desk.send("@Ann hello");
    assert_eq!(desk.agents[0].given.len(), 1);
}

#[test]
fn a_clear_right_behind_the_first_turn_is_read_anew() {
    for moves in [false, true] {
        let mut desk = Desk::of(&["Ann"]);
        desk.send_only("@Ann one");
        let (call, _) = desk.carry().unwrap();
        // Given, answered and cleared before the group hears of any of it.
        desk.agents[0].says(1, "One.");
        desk.agents[0].clears();
        if moves {
            desk.agents[0].moves();
        }
        desk.hear((call, Answer::Nothing));
        desk.look();
        assert_eq!(desk.told(), [(Was::Cleared, ANN)]);
        desk.send("@Ann two");
        assert!(desk.last_prompt(0).contains("@Ann one"));
    }
}

#[test]
fn a_name_is_whose_it_was_when_its_prompt_was_written() {
    let mut desk = Desk::of(&["Ann", "Bob", "Cid"]);
    desk.send("@Ann ask Bob");
    desk.keeper.rename(&mut desk.disk, BOB, "Rob").unwrap();
    desk.keeper.rename(&mut desk.disk, 3, "Bob").unwrap();
    desk.reply(0, "@Bob, are you there?");
    assert_eq!(desk.agents[1].given.len(), 1);
    assert_eq!(desk.agents[2].given.len(), 0);
    // The owner sees the names of now.
    desk.send("@Bob hello");
    assert_eq!(desk.agents[2].given.len(), 1);
    assert_eq!(desk.told(), [(Was::Renamed, BOB), (Was::Renamed, 3)]);
    assert_eq!(
        desk.keeper.rename(&mut desk.disk, 9, "Bob"),
        Err(Refused::NotIn)
    );
}

#[test]
fn the_name_of_one_that_left_asks_nobody_until_another_has_it() {
    let mut desk = Desk::of(&["Backend", "Backend API"]);
    desk.send("@Backend API go");
    assert_eq!(
        (desk.agents[0].given.len(), desk.agents[1].given.len()),
        (0, 1)
    );
    desk.reply(1, "Done.");
    desk.keeper.remove(&mut desk.disk, 2, None).unwrap();
    desk.settle();
    desk.send("@Backend API more");
    assert_eq!(
        (desk.agents[0].given.len(), desk.agents[1].given.len()),
        (0, 1)
    );
    desk.agents.push(Agent::new(2));
    desk.add(2, "Backend API").unwrap();
    desk.settle();
    desk.send("@Backend API and you?");
    assert_eq!(
        (desk.agents[0].given.len(), desk.agents[2].given.len()),
        (0, 1)
    );
    desk.send("@Backend hello");
    assert_eq!(desk.agents[0].given.len(), 1);
}

#[test]
fn a_deleted_chat_leaves_and_what_it_wrote_stays() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann go");
    desk.reply(0, "Done.");
    desk.send("@Ann more");
    desk.at(0, Agent::is_deleted);
    assert_eq!(desk.told(), [(Was::Left, ANN)]);
    assert_eq!(desk.group().member(ANN).unwrap().is, MemberIs::Left);
    desk.send("@Bob and you?");
    assert!(desk.last_prompt(1).contains("From agent \"Ann\""));
}

#[test]
fn one_that_moved_is_joined_there_and_its_turn_goes_on() {
    let mut desk = Desk::of(&["Ann"]);
    let one = desk.send("@Ann one");
    let two = desk.send("@Ann two");
    desk.agents[0].says(1, "One.");
    desk.at(0, Agent::moves);
    desk.at(0, |ann| ann.ends(None));
    assert!(desk.turn(one, ANN).answered);
    assert_eq!(desk.agents[0].given.len(), 2);
    assert_eq!(desk.turn(two, ANN).is, TurnIs::Given);
    assert_eq!(desk.told(), []);
}

#[test]
fn removed_in_a_turn_and_added_again_it_is_another() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann one");
    let two = desk.send("@Ann two");
    desk.agents[0].off = true;
    desk.keeper.remove(&mut desk.disk, ANN, None).unwrap();
    let no = desk.add(0, "Ann").unwrap();
    desk.settle();
    assert_eq!(no, 3);
    assert_eq!(
        desk.ask(two, ANN),
        AskState::Cancelled(Cancelled::MemberLeft)
    );
    desk.agents[0].off = false;
    desk.look();
    assert_eq!(
        desk.agents[0].member(),
        Some(no),
        "it left first, and then joined"
    );
    // What it says to the old one stays in its own chat.
    desk.reply(0, "One.");
    assert_eq!(desk.said().len(), 2);
    let three = desk.send("@Ann three");
    assert_eq!(desk.turn(three, no).is, TurnIs::Given);
    assert_eq!(desk.agents[0].given.len(), 2);
}

/// A turn that is over and may still get a late word, and a new one: a call for each is out.
fn two_calls_out(desk: &mut Desk, happens: impl FnOnce(&mut Agent)) -> i64 {
    desk.send("@Ann one");
    desk.reply(0, "One.");
    happens(&mut desk.agents[0]);
    desk.keeper.look(&mut desk.disk, None).unwrap();
    let n = desk.send_only("@Ann two");
    assert_eq!(desk.disk.calls.len(), 2);
    n
}

#[test]
fn two_calls_that_miss_one_that_moved_join_it_once_and_it_is_asked() {
    for joined_between in [false, true] {
        let mut desk = Desk::of(&["Ann"]);
        let n = two_calls_out(&mut desk, Agent::moves);
        let (first, second) = (desk.carry().unwrap(), desk.carry().unwrap());
        desk.hear(first);
        if joined_between {
            let joined = desk.carry().unwrap();
            desk.hear(joined);
        }
        desk.hear(second);
        desk.settle();
        assert_eq!(desk.turn(n, ANN).is, TurnIs::Given);
        assert_eq!(desk.agents[0].given.len(), 2);
    }
}

#[test]
fn a_turn_for_the_chat_before_is_written_anew_when_another_call_told_of_the_clear() {
    let mut desk = Desk::of(&["Ann"]);
    let n = two_calls_out(&mut desk, Agent::clears);
    desk.settle();
    assert_eq!(desk.told(), [(Was::Cleared, ANN)]);
    assert_eq!(desk.turn(n, ANN).is, TurnIs::Given);
    assert!(desk.last_prompt(0).contains("  > One."), "read anew");
}

#[test]
fn a_member_that_left_leaves_also_where_its_chat_comes_back_to() {
    let mut desk = Desk::of(&["Ann"]);
    desk.at(0, Agent::moves);
    desk.keeper.remove(&mut desk.disk, ANN, None).unwrap();
    desk.settle();
    desk.agents[0].moves();
    assert_eq!(desk.agents[0].member(), Some(ANN), "nobody told that one");
    assert_eq!(desk.add(0, "Ann"), Ok(BOB));
    desk.settle();
    assert_eq!(desk.agents[0].member(), Some(BOB));
    let n = desk.send("@Ann hello");
    assert_eq!(desk.turn(n, BOB).is, TurnIs::Given);
    assert_eq!(desk.group().member(ANN).unwrap().is, MemberIs::Left);
}

#[test]
fn a_join_that_arrives_after_its_leave_keeps_nobody_out() {
    let mut desk = Desk::empty();
    desk.agents.push(Agent::new(0));
    desk.add(0, "Ann").unwrap();
    let late = desk.disk.calls.pop_front().unwrap();
    desk.hear((late.id, Answer::Nothing));
    desk.keeper.remove(&mut desk.disk, ANN, None).unwrap();
    desk.look();
    desk.agents[0].call(&late);
    assert_eq!(desk.add(0, "Ann"), Ok(BOB));
    desk.settle();
    assert_eq!(desk.agents[0].member(), Some(BOB));
}

#[test]
fn what_waited_where_the_chat_left_is_asked_in_a_new_turn_when_it_is_back() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].is = Is::Busy;
    let n = desk.send("@Ann hello");
    let before = desk.turn(n, ANN).id.clone();
    desk.agents[0].moves();
    desk.agents[0].moves();
    desk.agents[0].is = Is::Resting;
    desk.look();
    assert_ne!(desk.turn(n, ANN).id, before);
    assert_eq!(desk.turn(n, ANN).is, TurnIs::Given);
    assert_eq!(desk.agents[0].given.len(), 1);
}

#[test]
fn until_the_transcript_is_read_where_it_came_nothing_is_lost_or_given_again() {
    for heard in [true, false] {
        let mut desk = Desk::of(&["Ann"]);
        let n = desk.send_only("@Ann hello");
        let (call, answer) = desk.carry().unwrap();
        desk.hear((call, if heard { answer } else { Answer::Nothing }));
        desk.settle();
        desk.agents[0].says(1, "One.");
        desk.agents[0].reading = true;
        desk.at(0, Agent::moves);
        assert!(!desk.turn(n, ANN).answered && desk.turn(n, ANN).is.is_open());
        desk.at(0, |ann| ann.reading = false);
        assert!(desk.turn(n, ANN).answered);
        assert_eq!(desk.agents[0].given.len(), 1);
    }
}

#[test]
fn a_worker_that_lets_none_leave_is_asked_once_for_each_look() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].refuses = true;
    desk.keeper.remove(&mut desk.disk, ANN, None).unwrap();
    desk.settle();
    assert_eq!(desk.group().member(ANN).unwrap().is, MemberIs::Leaving);
    desk.agents[0].refuses = false;
    desk.look();
    assert_eq!(desk.group().member(ANN).unwrap().is, MemberIs::Left);
}
