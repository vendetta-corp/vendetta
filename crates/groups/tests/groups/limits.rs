//! How much people and agents may ask before the owner writes again (row P6).

use crate::desk::*;
use vendetta_groups::*;

/// Asks agent `no` once and lets it answer.
fn round(desk: &mut Desk, by: No, no: No) -> bool {
    let (_, effects) = desk.send(by, &[no], "Again");
    let Some(start) = starts(&effects).pop() else {
        return false;
    };
    desk.take(&start);
    desk.reply(no, &start.turn, "Yes");
    desk.over(no, &start.turn, None);
    // Nobody counts a slow writer.
    desk.ms += 60_000;
    true
}

#[test]
fn a_persons_asks_are_held_after_twenty_until_the_owner_writes() {
    let mut desk = Desk::of(&["Backend API"], &["Ana", "Ben"]);
    let (ana, ben) = (2, 3);
    for _ in 0..PERSON_ASKS {
        assert!(round(&mut desk, ana, API));
    }
    let (held, effects) = desk.send(ana, &[API], "And once more");
    assert_eq!(starts(&effects), []);
    assert_eq!(told(&effects), [(OWNER, Told::Held)]);
    assert_eq!(desk.shown(&held, API), Shown::Held(Held::Person));
    // Also after a restart, and for a Resend; not for another person.
    desk.restart(false);
    desk.state(API, State::Rest);
    desk.read(API, vec![]);
    let (more, _) = desk.send(ana, &[API], "Hello?");
    assert_eq!(desk.shown(&more, API), Shown::Held(Held::Person));
    assert!(round(&mut desk, ben, API));

    // Her own note, his note, the owner's note to them: she still waits.
    desk.send(OWNER, &[ana], "One moment");
    assert_eq!(desk.shown(&held, API), Shown::Held(Held::Person));
    // Let through one by one, or all by the owner's next message.
    let start = one_start(&desk.go(Event::Release {
        entry: more.clone(),
    }));
    let again = desk.message(ana, &[API], "And once more", "send-21");
    assert_eq!(desk.sent(again, "And once more").unwrap().0, held);
    assert_eq!(start.carried.len(), 1);
    desk.take(&start);
    assert_eq!(desk.keeper.group().person(ana).unwrap().asks, PERSON_ASKS);
    let (mine, _) = desk.send(OWNER, &[API], "I am here");
    let start = one_start(&desk.over(API, &start.turn, None));
    let asked: Vec<_> = start.carried.iter().filter(|one| one.asked).collect();
    assert_eq!(asked.len(), 2);
    assert_eq!((&asked[0].entry, &asked[1].entry), (&held, &mine));
    // It counts for her new twenty.
    assert_eq!(desk.keeper.group().person(ana).unwrap().asks, 1);
}

#[test]
fn what_goes_on_after_the_owner_writes_counts_for_the_new_twenty() {
    let names: Vec<String> = (1..=8).map(|no| format!("Agent {no}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut desk = Desk::of(&names, &["Ana"]);
    let (ana, all) = (9, (1..=8).collect::<Vec<No>>());
    for no in &all {
        desk.state(*no, State::Away);
    }
    // One ask for each agent a message is for: the third holds four.
    let sent: Vec<String> = (0..PERSON_WAITING)
        .map(|_| desk.send(ana, &all, "All of you").0)
        .collect();
    let held = |desk: &Desk| -> usize {
        let asks = sent.iter().flat_map(|id| &desk.entry(id).asks);
        asks.filter(|ask| ask.state == AskState::Held(Held::Person))
            .count()
    };
    assert_eq!(held(&desk), 64 - 20);
    desk.send(OWNER, &[1], "I am here");
    assert_eq!(held(&desk), 64 - 40);
    assert_eq!(desk.keeper.group().person(ana).unwrap().asks, PERSON_ASKS);
    desk.send(OWNER, &[1], "Still here");
    desk.send(OWNER, &[1], "And here");
    assert_eq!(held(&desk), 0);
}

#[test]
fn a_person_sends_ten_a_minute_and_eight_may_wait() {
    let mut desk = Desk::of(&["Backend API"], &["Ana", "Ben"]);
    let (ana, ben) = (2, 3);
    desk.state(API, State::Away);
    for at in 0..PERSON_WAITING {
        desk.send(ana, &[API], &format!("Message {at}"));
    }
    let full = desk.try_send(ana, &[API], "One more");
    assert_eq!(full.unwrap_err(), Refused::TooMany);
    // Notes wait for nobody.
    desk.send(ana, &[ben], "It hangs");
    desk.send(ana, &[ben], "Or not");
    let fast = desk.try_send(ana, &[ben], "Hello?");
    assert_eq!(fast.unwrap_err(), Refused::TooFast);
    desk.restart(true);
    let fast = desk.try_send(ana, &[ben], "Hello?");
    assert_eq!(fast.unwrap_err(), Refused::TooFast);
    // It crowds out nobody else, and the owner's goes first.
    desk.send(ben, &[API], "Mine");
    for at in 0..20 {
        desk.send(OWNER, &[API], &format!("Owner {at}"));
    }
    let start = one_start(&desk.state(API, State::Rest));
    assert_eq!(start.carried.iter().filter(|one| one.asked).count(), 29);
    // One that is cancelled waits no longer.
    desk.ms += 60_000;
    desk.send(ana, &[API], "Later");
}

#[test]
fn agents_go_on_after_a_persons_message_within_the_same_six() {
    let mut desk = Desk::of(&["Backend API", "iOS app"], &["Ana"]);
    let ana = 3;
    let mut held = 0;
    for _ in 0..9 {
        let (_, effects) = desk.send(ana, &[API], "Ask it");
        let start = one_start(&effects);
        desk.take(&start);
        let (reply, effects) = desk.reply(API, &start.turn, "@iOS app?");
        desk.over(API, &start.turn, None);
        match starts(&effects).pop() {
            Some(asks) => {
                desk.take(&asks);
                desk.over(IOS, &asks.turn, None);
            }
            None => {
                assert_eq!(desk.shown(&reply, IOS), Shown::Held(Held::Agents));
                held += 1;
            }
        }
        desk.ms += 60_000;
    }
    assert_eq!((held, desk.keeper.group().agent_asks), (3, AGENT_ASKS));
}
