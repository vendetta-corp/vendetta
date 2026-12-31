//! What a prompt carries, and what is too much for one.

use crate::{desk::Desk, workers::Is};
use std::time::{Duration, Instant};
use vendetta_groups::*;
use vendetta_protocol::group_prompt::{MAX_ASKED, MAX_PROMPT, quoted_len};

#[test]
fn a_turn_carries_what_was_said_since_the_last_and_what_each_answers() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann @Bob what is the plan?");
    desk.reply(0, "Three steps.");
    desk.reply(1, "@Ann, which is first?");
    let prompt = desk.last_prompt(0);
    assert!(prompt.starts_with("Vendetta group: \"The release\", turn 00000000000000"));
    assert!(prompt.contains("Members: \"Ann\" (you), \"Bob\"."));
    assert!(prompt.contains("Agent \"Bob\" asks you; the owner has not."));
    assert!(prompt.contains(
        "] From agent \"Bob\", to you, 14:03, a reply to \"\\@Ann \\@Bob what is the plan?\":\n  > "
    ));
    assert!(!prompt.contains("Three steps."), "its own");
    desk.reply(0, "The tests.");
    let send = Send {
        files: 2,
        ..desk.message("@Bob go")
    };
    desk.keeper.send(&mut desk.disk, &send).unwrap();
    desk.settle();
    let prompt = desk.last_prompt(1);
    assert!(prompt.contains(" 1] From agent \"Ann\", 14:02, a reply to \""));
    assert!(
        prompt.contains(" 2] From agent \"Ann\", 14:04, a reply to \"\\@Ann, which is first?\"")
    );
    assert!(prompt.contains(" 3] From the owner, to you, 14:05, with 2 files:\n@Bob go\n"));
    assert!(!prompt.contains("not here"));
}

#[test]
fn a_message_too_long_is_refused_as_it_is_quoted() {
    let mut desk = Desk::of(&["Ann"]);
    let most = "x".repeat(MAX_ASKED - quoted_len(""));
    desk.send(&format!("@Ann {}", "y".repeat(MAX_ASKED / 2)));
    // Each line takes its quote.
    for text in [format!("{most}xxxxxx"), "\n".repeat(MAX_ASKED / 4)] {
        let send = desk.message(&text);
        assert_eq!(
            desk.keeper.send(&mut desk.disk, &send),
            Err(Refused::TooLong)
        );
    }
    assert_eq!(desk.said().len(), 1);
}

#[test]
fn a_long_reply_is_cut_for_whom_it_asks_and_whole_in_the_log() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann go");
    let long = format!("@Bob read this. {}", "z".repeat(100_000));
    desk.reply(0, &long);
    assert_eq!(desk.said()[1], long);
    assert!(desk.last_prompt(1).contains(", cut here:\n"));
    assert!(desk.last_prompt(1).len() < MAX_ASKED + 4096);
}

#[test]
fn what_does_not_fit_waits_for_the_next_turn_the_owners_first() {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Bob ask Ann");
    desk.agents[0].is = Is::Busy;
    let long = "w".repeat(21_000);
    desk.reply(1, &format!("@Ann A {long}"));
    for name in ["B", "C", "D"] {
        desk.send(&format!("@Ann {name} {long}"));
    }
    desk.is(0, Is::Resting);
    let has =
        |prompt: &str| ["A", "B", "C", "D"].map(|name| prompt.contains(&format!("nn {name} w")));
    assert_eq!(has(desk.last_prompt(0)), [false, true, true, false]);
    desk.at(0, |ann| ann.ends(None));
    // One of an agent's behind it goes with it.
    assert_eq!(has(desk.last_prompt(0)), [true, false, false, true]);
    assert!(
        desk.prompts(0)
            .iter()
            .all(|prompt| prompt.len() <= MAX_PROMPT)
    );
    desk.at(0, |ann| ann.ends(None));
    assert_eq!(desk.agents[0].given.len(), 2);
}

#[test]
fn a_message_gone_from_the_log_is_no_ask() {
    let mut desk = Desk::of(&["Ann"]);
    let one = desk.send("@Ann one");
    let two = desk.send("@Ann two");
    desk.disk.gone.push(two);
    desk.reply(0, "One.");
    assert_eq!(desk.ask(two, 1), AskState::Cancelled(Cancelled::Lost));
    assert!(desk.turn(one, 1).answered);
    assert_eq!(desk.agents[0].given.len(), 1);
}

#[test]
fn the_largest_group_is_small_and_its_steps_are_quick() {
    let names: Vec<String> = (1..=8).map(|no| format!("Agent of part {no}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut desk = Desk::of(&names);
    let all: String = names.iter().map(|name| format!("@{name} ")).collect();
    desk.send(&all);
    for at in 0..8 {
        desk.reply(at, "Here.");
    }
    // The rest is copies of this first message's asks and turns.
    let mut file: serde_json::Value = serde_json::from_slice(&desk.disk.file).unwrap();
    for (of, id) in [("asks", "turn"), ("turns", "id")] {
        let first = file[of].as_array().unwrap().clone();
        let copies = (1..80).flat_map(|copy| {
            first.iter().cloned().map(move |mut one| {
                one[id] = format!("{copy:03}{}", &one[id].as_str().unwrap()[3..]).into();
                one
            })
        });
        let copies: Vec<_> = copies.collect();
        file[of].as_array_mut().unwrap().splice(0..0, copies);
    }
    desk.keeper = Keeper::open(&serde_json::to_vec(&file).unwrap()).unwrap();
    desk.send(&all);
    let group = desk.group();
    assert_eq!(
        (group.asks.len(), group.turns.len()),
        (500, 500),
        "what is over goes"
    );
    assert!(
        desk.disk.file.len() < 320 * 1024,
        "{}",
        desk.disk.file.len()
    );
    // The quickest of some: the rest is what else this computer does.
    let quickest = (0..5).map(|_| {
        let send = desk.message(&all);
        let begun = Instant::now();
        desk.keeper.send(&mut desk.disk, &send).unwrap();
        begun.elapsed()
    });
    let quickest = quickest.min().unwrap();
    assert!(quickest < Duration::from_millis(200), "{quickest:?}");
}
