//! Who is asked what, when, and once.

use crate::{
    desk::Desk,
    workers::{Agent, Is},
};
use vendetta_groups::*;

const ANN: No = 1;
const BOB: No = 2;

#[test]
fn only_whom_a_message_names_or_answers_is_asked() {
    let mut desk = Desk::of(&["Ann", "Bob", "Cid"]);
    let n = desk.send("@ann and @\"Cid\", where are we? `@Bob`");
    assert_eq!(
        desk.group()
            .asks
            .iter()
            .map(|ask| ask.member)
            .collect::<Vec<_>>(),
        [1, 3]
    );
    desk.reply(0, "Done.");
    assert_eq!(desk.disk.rows.last().unwrap().data.re, Some(n));
    let re = Some(desk.disk.rows.len() as i64);
    let send = Send {
        re,
        ..desk.message("Thanks. And the rest?")
    };
    let n = desk.keeper.send(&mut desk.disk, &send).unwrap();
    desk.settle();
    assert_eq!(desk.group().ask(n, ANN).unwrap().from, OWNER);
    desk.send("To nobody.");
    assert_eq!(desk.group().asks.len(), 3);
    assert_eq!(desk.agents[1].given.len(), 0);
}

#[test]
fn a_message_that_answers_none_of_the_group_is_refused() {
    let mut desk = Desk::of(&["Ann"]);
    let last = desk.send("To nobody.");
    for re in [i64::MIN, -1, 0, last + 1, i64::MAX] {
        let send = Send {
            re: Some(re),
            ..desk.message("@Ann go")
        };
        let sent = desk.keeper.send(&mut desk.disk, &send);
        assert_eq!(sent, Err(Refused::NoMessage), "{re}");
    }
    assert_eq!(desk.disk.rows.len() as i64, last);
}

#[test]
fn a_message_sent_again_is_the_same_also_over_a_crash() {
    let mut desk = Desk::of(&["Ann"]);
    for (fails, written) in [
        (0, false),
        (1, false),
        (2, false),
        (2, true),
        (4, false),
        (5, true),
    ] {
        let send = desk.message("@Ann go");
        let before = desk.disk.rows.len();
        desk.disk.fails = Some((fails, written));
        let _ = desk.keeper.send(&mut desk.disk, &send);
        desk.restart();
        let n = desk.keeper.send(&mut desk.disk, &send).unwrap();
        desk.settle();
        assert_eq!(n, before as i64 + 1);
        assert_eq!(desk.disk.rows.len(), before + 1);
        assert_eq!(desk.agents[0].given.len(), before);
        desk.agents[0].ends(None);
        desk.look();
    }
}

#[test]
fn a_call_without_an_answer_is_made_again_under_the_same_id() {
    let mut desk = Desk::of(&["Ann"]);
    desk.send_only("@Ann go");
    // It arrives, and nobody hears.
    let (call, _) = desk.carry().unwrap();
    desk.hear((call, Answer::Nothing));
    assert!(desk.disk.calls.is_empty(), "not before the next look");
    desk.look();
    assert_eq!(desk.agents[0].given.len(), 1);
    desk.restart();
    assert_eq!(desk.agents[0].given.len(), 1);
    assert_eq!(desk.group().turns.len(), 1);
}

#[test]
fn a_reply_lands_once_over_a_restart_and_a_doubled_answer() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.agents[0].says(1, "First.");
    desk.agents[0].says(2, "Second.");
    desk.agents[0].page = 1;
    for fails in 0..12 {
        desk.disk.fails = Some((fails, fails % 2 == 0));
        let _ = desk.keeper.look(&mut desk.disk, None);
        while let Some((call, answer)) = desk.carry() {
            let _ = desk.keeper.answered(&mut desk.disk, call, answer.clone());
            let _ = desk.keeper.answered(&mut desk.disk, call, answer);
        }
        desk.restart();
    }
    assert_eq!(desk.said(), ["@Ann go", "First.", "Second."]);
    assert!(desk.turn(n, ANN).answered);
}

#[test]
fn one_out_of_reach_or_at_work_gets_all_it_was_asked_meanwhile_in_one_turn() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].off = true;
    desk.send("@Ann one");
    desk.send("@Ann two");
    desk.agents[0].off = false;
    desk.agents[0].is = Is::Busy;
    desk.look();
    desk.send("@Ann three");
    assert_eq!(desk.agents[0].given.len(), 0);
    desk.is(0, Is::Resting);
    let [prompt] = desk.prompts(0)[..] else {
        panic!("one turn")
    };
    let at = ["one", "two", "three"].map(|text| prompt.find(&format!("@Ann {text}")).unwrap());
    assert!(at.is_sorted());
    // While it runs, the next waits.
    desk.send("@Ann four");
    assert_eq!(desk.agents[0].given.len(), 1);
    desk.reply(0, "Done with three.");
    assert_eq!(desk.agents[0].given.len(), 2);
    assert!(desk.last_prompt(0).contains("@Ann four") && !desk.last_prompt(0).contains("three"));
}

#[test]
fn one_given_as_it_was_taken_back_is_not_given_twice() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].is = Is::Busy;
    let one = desk.send("@Ann one");
    let two = desk.send_only("@Ann two");
    // Given just before the call that would take it back.
    desk.agents[0].is = Is::Resting;
    desk.agents[0].goes_on();
    desk.settle();
    assert_eq!(desk.turn(one, ANN).is, TurnIs::Given);
    assert_eq!(desk.ask(two, ANN), AskState::Waiting);
    desk.reply(0, "One.");
    assert_eq!(desk.agents[0].given.len(), 2);
    assert_eq!(desk.turn(two, ANN).is, TurnIs::Given);
}

#[test]
fn one_that_may_have_arrived_is_given_to_nobody_again() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.at(0, |ann| ann.turns[0].state = TurnState::MayHaveArrived);
    assert_eq!(desk.turn(n, ANN).is, TurnIs::MayHaveArrived);
    desk.restart();
    assert_eq!(desk.agents[0].given.len(), 1);
    // A later word of it settles it.
    desk.at(0, |ann| {
        ann.turns[0].state = TurnState::Over;
        ann.says(1, "I had it.");
    });
    assert_eq!(desk.turn(n, ANN).is, TurnIs::Over);
    assert!(desk.turn(n, ANN).answered);
}

#[test]
fn a_worker_that_lost_a_turn_it_gave_is_not_given_it_again() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.at(0, |ann| ann.turns.clear());
    assert_eq!(desk.turn(n, ANN).is, TurnIs::MayHaveArrived);
    assert!(desk.turn(n, ANN).closed);
}

#[test]
fn a_worker_that_takes_none_is_asked_once_for_each_look() {
    let mut desk = Desk::of(&["Ann"]);
    desk.send_only("@Ann go");
    let (call, _) = desk.carry().unwrap();
    let read = TurnRead {
        state: TurnState::Unknown,
        why: None,
        waits_for: None,
        resets_ms: None,
        conversation: desk.agents[0].key(),
        replies: Vec::new(),
        more: true,
        own_chat: false,
        closed: false,
    };
    desk.hear((call, Answer::Turn(read)));
    assert!(desk.disk.calls.is_empty());
    desk.keeper.look(&mut desk.disk, None).unwrap();
    assert_eq!(desk.disk.calls.len(), 1);
}

#[test]
fn an_answer_in_its_own_chat_is_said_without_its_words() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.at(0, |ann| {
        ann.running().unwrap().own_chat = true;
        ann.ends(None);
    });
    desk.restart();
    assert_eq!(desk.told(), [(Was::OwnChat, ANN)]);
    assert!(desk.turn(n, ANN).own_chat);
}

#[test]
fn a_late_result_lands_and_asks() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann go");
    desk.reply(0, "It runs in the background.");
    desk.at(0, |ann| ann.says(1, "Finished. @Bob, look at it."));
    assert_eq!(desk.said().len(), 3);
    assert_eq!(desk.agents[1].given.len(), 1);
    assert!(desk.last_prompt(1).contains("Agent \"Ann\" asks you"));
}

#[test]
fn one_that_ended_without_an_answer_is_asked_again_by_the_owner_alone() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.at(0, |ann| ann.ends(Some(TurnEnd::Error)));
    assert_eq!(desk.turn(n, ANN).why, Some(TurnEnd::Error));
    assert_eq!(desk.agents[0].given.len(), 1);
    desk.keeper
        .ask_again(&mut desk.disk, OWNER, n, ANN)
        .unwrap();
    assert_eq!(
        desk.keeper.ask_again(&mut desk.disk, OWNER, n, ANN),
        Err(Refused::NotNow)
    );
    desk.settle();
    assert_eq!(desk.agents[0].given.len(), 2);
    desk.reply(0, "Now.");
    assert_eq!(
        desk.keeper.ask_again(&mut desk.disk, OWNER, n, ANN),
        Err(Refused::NotNow)
    );
}

#[test]
fn an_exited_agent_starts_for_the_owner_and_not_for_an_agent() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.at(1, Agent::exits);
    desk.send("@Ann ask Bob");
    desk.reply(0, "@Bob, are you there?");
    let n = desk.disk.rows.len() as i64;
    assert_eq!(desk.ask(n, BOB), AskState::Held);
    desk.restart();
    assert_eq!(desk.agents[1].given.len(), 0);
    // Let go, it is the owner's word.
    desk.keeper
        .ask_again(&mut desk.disk, OWNER, n, BOB)
        .unwrap();
    desk.settle();
    assert_eq!(desk.agents[1].given.len(), 1);
    desk.at(1, Agent::exits);
    desk.send("@Bob go on");
    assert_eq!(desk.agents[1].given.len(), 2);
}

#[test]
fn what_the_owner_ended_at_the_agent_is_not_asked_again() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].is = Is::Busy;
    let n = desk.send("@Ann go");
    desk.at(0, Agent::is_closed);
    desk.restart();
    assert_eq!(desk.turn(n, ANN).is, TurnIs::Cancelled);
    assert_eq!(desk.agents[0].given.len(), 0);
}

/// Ann and Bob ask each other for as long as they are given turns.
fn talk(desk: &mut Desk) {
    for _ in 0..40 {
        for (at, text) in [(0, "@Bob, and you?"), (1, "@Ann, and you?")] {
            if desk.agents[at].running().is_some() {
                desk.reply(at, text);
            }
        }
    }
}

#[test]
fn agents_that_ask_each_other_are_held_after_six_until_the_owner_writes() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann begin");
    desk.reply(0, "@Bob, and you?");
    desk.restart();
    talk(&mut desk);
    assert_eq!(
        desk.agents[0].given.len() + desk.agents[1].given.len(),
        1 + 6
    );
    let held = desk.disk.rows.len() as i64;
    assert_eq!(desk.ask(held, BOB), AskState::Held);
    // Let go it is one more, and what it asks is held again.
    desk.keeper
        .ask_again(&mut desk.disk, OWNER, held, BOB)
        .unwrap();
    desk.settle();
    talk(&mut desk);
    assert_eq!(desk.agents[1].given.len(), 4);
    let held = desk.disk.rows.len() as i64;
    assert_eq!(desk.ask(held, ANN), AskState::Held);
    desk.send("To nobody.");
    assert_eq!(
        desk.ask(held, ANN),
        AskState::Cancelled(Cancelled::Outdated)
    );
    assert_eq!(desk.group().agent_asks, 0);
}

#[test]
fn one_message_of_an_agents_that_asks_seven_has_six_asked() {
    let names = ["Ann", "Bob", "Cid", "Dee", "Eve", "Fay", "Gus", "Hal"];
    let mut desk = Desk::of(&names);
    desk.send("@Ann begin");
    desk.reply(0, "@Bob @Cid @Dee @Eve @Fay @Gus @Hal @Ann @owner: ready?");
    let n = desk.disk.rows.len() as i64;
    let held = |desk: &Desk| {
        let states = (2..=8).map(|no| desk.ask(n, no));
        states.filter(|state| *state == AskState::Held).count()
    };
    assert_eq!(held(&desk), 1);
    assert!(desk.group().ask(n, ANN).is_none() && desk.group().ask(n, OWNER).is_none());
    assert_eq!(
        desk.agents
            .iter()
            .filter(|one| one.given.len() == 1)
            .count(),
        7
    );
}

#[test]
fn a_stop_drops_what_waits_and_ends_what_runs() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    let one = desk.send("@Ann one");
    let two = desk.send("@Ann two");
    desk.agents[1].off = true;
    let three = desk.send("@Bob three");
    desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
    desk.settle();
    assert_eq!(desk.turn(one, ANN).why, Some(TurnEnd::Interrupted));
    assert_eq!(desk.ask(two, ANN), AskState::Cancelled(Cancelled::Stopped));
    // Its computer may be off for long: it never runs there either.
    desk.agents[1].off = false;
    desk.restart();
    assert_eq!(
        desk.ask(three, BOB),
        AskState::Cancelled(Cancelled::Stopped)
    );
    assert_eq!(desk.agents[1].given.len(), 0);
    assert_eq!(desk.agents[0].given.len(), 1);
    // A late word of it asks nobody.
    desk.at(0, |ann| ann.says(1, "@Bob, go on."));
    assert_eq!(desk.said().last(), Some(&"@Bob, go on."));
    assert_eq!(desk.agents[1].given.len(), 0);
    // With nothing to end, nothing is told.
    let rows = desk.disk.rows.len();
    desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
    assert_eq!(desk.disk.rows.len(), rows);
}

#[test]
fn a_stop_behind_a_turn_that_is_over_keeps_its_late_word_from_asking() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann one");
    desk.reply(0, "It runs in the background. @Bob, wait for it.");
    desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
    desk.settle();
    desk.at(0, |ann| ann.says(1, "Finished. @Bob, look at it."));
    assert_eq!(desk.agents[1].given.len(), 1);
    assert_eq!(desk.group().asks.len(), 2);
}

#[test]
fn a_stop_with_nothing_open_keeps_a_late_word_from_asking() {
    for state in [TurnState::Over, TurnState::MayHaveArrived] {
        let mut desk = Desk::of(&["Ann", "Bob"]);
        let n = desk.send("@Ann one");
        desk.at(0, |ann| ann.turns[0].state = state);
        assert!(!desk.turn(n, ANN).is.is_open());
        desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
        desk.settle();
        desk.at(0, |ann| {
            ann.turns[0].state = TurnState::Over;
            ann.says(1, "Finished. @Bob, look at it.");
        });
        assert_eq!(desk.said().last(), Some(&"Finished. @Bob, look at it."));
        assert_eq!(desk.agents[1].given.len(), 0);
    }
}

#[test]
fn a_stop_goes_out_until_the_members_worker_has_it() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    desk.agents[0].off = true;
    desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
    desk.settle();
    assert_eq!(desk.turn(n, ANN).is, TurnIs::Given);
    desk.restart();
    desk.agents[0].off = false;
    desk.look();
    assert_eq!(desk.turn(n, ANN).why, Some(TurnEnd::Interrupted));
}

#[test]
fn a_stop_that_was_heard_is_made_again_only_after_a_read() {
    let mut desk = Desk::of(&["Ann"]);
    let n = desk.send("@Ann go");
    // What each look asks while the turn goes on whatever its worker is told, and then once it is over.
    let asked = |desk: &mut Desk, state: TurnState| {
        let mut asked = Vec::new();
        while let Some(call) = desk.disk.calls.front() {
            asked.push(match call.what {
                What::Stop { .. } => "stop",
                What::Read { .. } => "read",
                _ => "other",
            });
            let answer = desk.carry().unwrap();
            desk.agents[0].turns[0].state = state;
            desk.hear(answer);
        }
        asked
    };
    desk.keeper.stop(&mut desk.disk, OWNER, None).unwrap();
    assert_eq!(asked(&mut desk, TurnState::Running), ["stop", "read"]);
    desk.keeper.look(&mut desk.disk, None).unwrap();
    let again = asked(&mut desk, TurnState::Running);
    assert_eq!(again, ["read", "stop", "read"]);
    desk.agents[0].turns[0].state = TurnState::Over;
    desk.keeper.look(&mut desk.disk, None).unwrap();
    assert_eq!(asked(&mut desk, TurnState::Over), ["read"]);
    assert!(!desk.turn(n, ANN).is.is_open());
}

#[test]
fn one_member_is_stopped_alone() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    let one = desk.send("@Ann @Bob one");
    let two = desk.send("@Ann @Bob two");
    desk.keeper.stop(&mut desk.disk, OWNER, Some(ANN)).unwrap();
    desk.settle();
    assert_eq!(desk.turn(one, ANN).why, Some(TurnEnd::Interrupted));
    assert_eq!(desk.ask(two, ANN), AskState::Cancelled(Cancelled::Stopped));
    assert_eq!(desk.turn(one, BOB).is, TurnIs::Given);
    desk.reply(1, "One.");
    assert_eq!(desk.agents[1].given.len(), 2);
    assert_eq!(
        desk.keeper.stop(&mut desk.disk, OWNER, Some(9)),
        Err(Refused::NotIn)
    );
}

#[test]
fn one_ask_is_cancelled_while_it_waits_and_is_in_nobodys_context() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].is = Is::Busy;
    let one = desk.send("@Ann one");
    let two = desk.send("@Ann two");
    // It waits at the worker already, beside the other.
    desk.keeper.cancel(&mut desk.disk, OWNER, one, ANN).unwrap();
    desk.settle();
    assert_eq!(desk.ask(one, ANN), AskState::Cancelled(Cancelled::Owner));
    desk.is(0, Is::Resting);
    let [prompt] = desk.prompts(0)[..] else {
        panic!("one turn")
    };
    assert!(prompt.contains("@Ann two") && !prompt.contains("From the owner, to you, 14:01"));
    assert_eq!(
        desk.keeper.cancel(&mut desk.disk, OWNER, two, ANN),
        Err(Refused::NotNow)
    );
}

#[test]
fn a_clock_that_steps_back_changes_no_order() {
    let mut desk = Desk::of(&["Ann"]);
    desk.agents[0].is = Is::Busy;
    desk.send("@Ann one");
    desk.disk.ms -= 7_200_000;
    desk.send("@Ann two");
    desk.is(0, Is::Resting);
    let prompt = desk.last_prompt(0);
    assert!(prompt.find("@Ann one").unwrap() < prompt.find("@Ann two").unwrap());
}
