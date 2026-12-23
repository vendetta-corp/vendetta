//! A group at its largest: 500 entries, eight agents and twelve people.

use crate::desk::*;
use std::time::{Duration, Instant};
use vendetta_groups::*;

const AGENTS: No = 8;

/// Every message asks all agents, each of which answers and names one more
/// person: the most a timeline saves of itself.
fn largest() -> Desk {
    let agents: Vec<String> = (1..=AGENTS)
        .map(|no| format!("Agent of part {no}"))
        .collect();
    let people: Vec<String> = (1..=12).map(|no| format!("Person {no}")).collect();
    let refs = |names: &'static [String]| names.iter().map(String::as_str).collect::<Vec<_>>();
    let mut desk = Desk::of(&refs(agents.leak()), &refs(people.leak()));
    desk.quick = true;
    let all: Vec<No> = (1..=AGENTS).collect();
    while desk.keeper.group().entries.len() < MAX_ENTRIES {
        let (_, effects) = desk.send(OWNER, &all, "Where are we?");
        for start in starts(&effects) {
            desk.take(&start);
            desk.reply(start.no, &start.turn, "Here, @Person 7. More to come.");
            desk.over(start.no, &start.turn, None);
        }
    }
    desk
}

#[test]
fn the_largest_group_is_small_and_its_steps_are_quick() {
    let mut desk = largest();
    let group = desk.keeper.group();
    assert_eq!(group.entries.len(), MAX_ENTRIES);
    assert_eq!(group.agents().count() + group.readers().count(), 20);
    let saved = desk.keeper.save().len();

    // A message to all, its eight starts, and what they answer. The quickest
    // of many: the rest is what else this computer does.
    let mut quickest = Duration::MAX;
    for at in 0..30 {
        let mut ids = (1 << 40) + (at << 8);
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
    Keeper::open(&desk.keeper.save(), []).unwrap();
    let opened = begun.elapsed();
    println!("saved: {saved} bytes; a step: {quickest:?}; opened in {opened:?}");
    assert!(saved < 1024 * 1024, "{saved}");
    assert!(quickest < Duration::from_millis(200), "{quickest:?}");
}
