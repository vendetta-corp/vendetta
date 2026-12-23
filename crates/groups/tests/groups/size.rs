//! A group at its largest: 500 entries, eight agents and 32 people.

use crate::desk::*;
use std::time::{Duration, Instant};
use vendetta_groups::*;

const AGENTS: No = 8;

/// Every message asks all agents, each of which answers and names a person:
/// the most a timeline saves of itself. Said once, and the rest is its copies.
fn largest() -> Desk {
    let agents: Vec<String> = (1..=AGENTS)
        .map(|no| format!("Agent of part {no}"))
        .collect();
    let people: Vec<String> = (1..=MAX_PEOPLE).map(|no| format!("Person {no}")).collect();
    let agents: Vec<&str> = agents.iter().map(String::as_str).collect();
    let people: Vec<&str> = people.iter().map(String::as_str).collect();
    let mut desk = Desk::of(&agents, &people);
    let all: Vec<No> = (1..=AGENTS).collect();
    let (_, effects) = desk.send(OWNER, &all, "Where are we?");
    for start in starts(&effects) {
        desk.take(&start);
        desk.reply(start.no, &start.turn, "Here, @Person 7. More to come.");
        desk.over(start.no, &start.turn, None);
    }
    let lasted = desk.ms;
    desk.changed(|group| {
        let (entries, turns) = (group.entries.clone(), group.turns.clone());
        let rounds = MAX_ENTRIES.div_ceil(entries.len());
        for round in 1..rounds as i64 {
            let later = |at_ms: &mut i64| *at_ms += lasted * round;
            let another = |id: &mut String| {
                let id_was = u64::from_str_radix(id, 16).unwrap();
                *id = format!("{:016x}", id_was + ((round as u64) << 32));
            };
            group
                .entries
                .extend(entries.iter().cloned().map(|mut entry| {
                    another(&mut entry.id);
                    later(&mut entry.at_ms);
                    if let Some(re) = &mut entry.re {
                        another(re);
                    }
                    for ask in &mut entry.asks {
                        if let AskState::InTurn { turn, .. } = &mut ask.state {
                            another(turn);
                        }
                    }
                    entry
                }));
            group.turns.extend(turns.iter().cloned().map(|mut turn| {
                another(&mut turn.id);
                later(&mut turn.at_ms);
                turn
            }));
        }
        // The first message goes with what is past the most a group keeps.
        let past = group.entries.len() - MAX_ENTRIES;
        assert!(past < entries.len());
        group.entries.drain(..past);
        group.turns.retain(|turn| {
            let asks = |entry: &Entry| entry.asks.iter().any(|ask| ask.turn() == Some(&turn.id));
            group.entries.iter().any(asks)
        });
        // Each agent has its own transcript, and a record an ID as long as
        // they are.
        let mut one = group.transcripts.remove(0);
        for no in 1..=AGENTS {
            one.no = no;
            one.of.session_id = format!("{no:036}");
            group.transcripts.push(one.clone());
        }
        let own = |record: &mut Record, no: No| {
            record.transcript = no;
            record.id = format!("{:036}", record.offset);
        };
        for turn in &mut group.turns {
            own(turn.prompt.as_mut().unwrap(), turn.member);
        }
        for entry in &mut group.entries {
            if let Kind::Reply(record) = &mut entry.kind {
                own(record, entry.from);
            }
        }
    });
    desk.ms += lasted * 60;
    // Not by the desk, which holds each step to everything.
    let mut ids = 1 << 40;
    let mut next = || {
        ids += 1;
        ids
    };
    for no in all {
        let mut now = Now {
            ms: desk.ms,
            ids: &mut next,
        };
        let state = State::Rest;
        let step = desk.keeper.step(&mut now, Event::State { no, state });
        step.unwrap().commit();
    }
    desk
}

#[test]
fn the_largest_group_is_small_and_its_steps_are_quick() {
    let mut desk = largest();
    let group = desk.keeper.group();
    assert_eq!(group.entries.len(), MAX_ENTRIES);
    assert_eq!(group.agents().count(), MAX_MEMBERS);
    assert_eq!(group.readers().count(), MAX_PEOPLE);
    let saved = desk.keeper.save().unwrap().len();

    // A message to all, its eight starts, and what they answer. The quickest
    // of some: the rest is what else this computer does.
    let mut quickest = Duration::MAX;
    for at in 0..5 {
        let mut ids = (1 << 41) + (at << 8);
        let mut now = Now {
            ms: desk.ms + 1,
            ids: &mut || {
                ids += 1;
                ids
            },
        };
        let all: Vec<No> = (1..=AGENTS).collect();
        let event = desk.message(OWNER, &all, "Go on", "timed");
        let begun = Instant::now();
        let step = desk.keeper.step(&mut now, event).unwrap();
        let took = begun.elapsed();
        assert!(step.save.is_some());
        quickest = quickest.min(took);
    }
    let begun = Instant::now();
    Keeper::open(&desk.keeper.save().unwrap(), []).unwrap();
    let opened = begun.elapsed();
    println!("saved: {saved} bytes; a step: {quickest:?}; opened in {opened:?}");
    assert!(saved < 320 * 1024, "{saved}");
    assert!(quickest < Duration::from_millis(200), "{quickest:?}");
}
