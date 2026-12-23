//! The rows of the plan's table that the keeper decides.

use crate::desk::*;
use vendetta_groups::*;
use vendetta_protocol::group_prompt::{From, MAX_ASKED, find, quoted_len};
use vendetta_protocol::rpc::groups::{Place, Resume, Why};

const TWO: [&str; 2] = ["Backend API", "iOS app"];
const THREE: [&str; 3] = ["Backend API", "iOS app", "Docs lead"];

fn queued(why: Why) -> Shown {
    Shown::Queued(Some(Waits::For {
        why,
        resets_ms: None,
    }))
}

fn asks_again(effects: &[Effect], turn: &str) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Ask { turn: asked, .. } if asked == turn))
}

fn stops(effects: &[Effect]) -> Vec<No> {
    let stop = |effect: &Effect| match effect {
        Effect::Stop { no, .. } => Some(*no),
        _ => None,
    };
    effects.iter().filter_map(stop).collect()
}

fn reads(effects: &[Effect]) -> Vec<Position> {
    let read = |effect: &Effect| match effect {
        Effect::Read { from, .. } => Some(from.clone()),
        _ => None,
    };
    effects.iter().filter_map(read).collect()
}

/// Rows 1 and 2.
#[test]
fn a_message_no_agent_took_is_given_again_after_a_crash_and_is_the_same_entry() {
    let mut desk = Desk::of(&TWO, &[]);
    desk.not(API, Why::Working);
    let event = desk.message(OWNER, &[API], "Ship it", "mine-1");
    let (entry, effects) = desk.sent(event.clone(), "Ship it").unwrap();
    assert_eq!(effects, []);
    assert_eq!(desk.shown(&entry, API), queued(Why::Working));

    // An update hands its text over: it goes as if nothing had been.
    let mut updated = desk.clone();
    updated.restart(true);
    let start = one_start(&updated.state(API, State::Rest));
    assert!(updated.write(&start).unwrap().contains("\nShip it\n"));

    // A crash does not: with nobody to give it again it says so and waits.
    desk.restart(false);
    assert_eq!(starts(&desk.state(API, State::Rest)), []);
    assert_eq!(desk.shown(&entry, API), Shown::NotDelivered);
    assert!(desk.ask(&entry, API).counts);
    let resend = Event::Resend {
        by: OWNER,
        entry: entry.clone(),
        member: None,
    };
    assert_eq!(desk.try_go(resend).unwrap_err(), Refused::NoText);
    let (again, effects) = desk.sent(event.clone(), "Ship it").unwrap();
    assert_eq!(again, entry);
    let start = one_start(&effects);
    desk.take(&start);
    // Once more, as an app that heard no answer: nothing goes twice.
    let (again, effects) = desk.sent(event, "Ship it").unwrap();
    assert_eq!((again, starts(&effects)), (entry.clone(), vec![]));
    assert_eq!(desk.keeper.group().entries.len(), 1);
    assert_eq!(desk.shown(&entry, API), Shown::Read);
}

/// Rows 2, 3 and 7.
#[test]
fn a_turn_without_an_answer_is_asked_about_and_never_started_again() {
    let mut desk = Desk::of(&TWO, &[]);
    let event = desk.message(OWNER, &[API], "Ship it", "mine-1");
    let (entry, effects) = desk.sent(event.clone(), "Ship it").unwrap();
    let start = one_start(&effects);
    let lost = desk.clone();

    // The link dropped in the call: nothing is asked before it is back.
    let effects = desk.go(Event::NoAnswer(Call::Turn(start.turn.clone())));
    assert_eq!(effects, []);
    assert_eq!(desk.go(Event::Linked), []);
    let effects = desk.state(API, State::Rest);
    assert!(asks_again(&effects, &start.turn), "{effects:?}");
    assert_eq!(starts(&effects), []);
    desk.go(Event::Started {
        turn: start.turn.clone(),
        answer: taken(),
    });
    assert_eq!(desk.shown(&entry, API), Shown::Read);

    // The keeper crashed, and its call never left: the member's worker knows
    // nothing of it, so what it asked waits for its text.
    let mut desk = lost;
    desk.restart(false);
    let effects = desk.state(API, State::Rest);
    assert!(asks_again(&effects, &start.turn), "{effects:?}");
    assert_eq!(desk.shown(&entry, API), Shown::Queued(None));
    let effects = desk.go(Event::Started {
        turn: start.turn.clone(),
        answer: rejected(Why::Unsent),
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.shown(&entry, API), Shown::NotDelivered);
    let (_, effects) = desk.sent(event, "Ship it").unwrap();
    assert_ne!(one_start(&effects).turn, start.turn);
}

/// Rows 4 and 19: read from the cursor, however often it is answered, and
/// however often the turn's prompt stands there.
#[test]
fn a_reply_lands_once_over_a_restart_and_a_doubled_answer() {
    let mut desk = Desk::of(&TWO, &[]);
    let (entry, turn) = desk.working(API, "How far is it?");
    let cursor = desk.keeper.group().member(API).unwrap().cursor.clone();
    desk.restart(false);
    let effects = desk.not(API, Why::Working);
    assert_eq!(reads(&effects)[0].cursor, cursor);
    assert_eq!(starts(&effects), []);

    let again = prompt(&turn);
    let found = desk.reply_found(API, &turn, "Half");
    let read = desk.reads(API, vec![again, found]);
    desk.reading.remove(&API);
    desk.go(read.clone());
    assert_eq!(desk.replies().len(), 1);
    // The same answer comes a second time, now and after the next read.
    desk.go(read.clone());
    desk.go(Event::More { no: API });
    desk.go(read);
    assert_eq!(desk.replies().len(), 1);
    let reply = desk.replies()[0].clone();
    assert_eq!(reply.re.as_deref(), Some(entry.as_str()));
    // The restart after that reads on from behind it.
    desk.restart(false);
    let effects = desk.state(API, State::Rest);
    assert_ne!(reads(&effects)[0].cursor, cursor);
}

/// Row 4: an agent at work writes much that is not the group's. It is read
/// once more after a restart, and the group is not saved for each piece of it.
#[test]
fn what_is_read_in_vain_is_not_saved() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, turn) = desk.working(API, "Go on");
    let before = desk.disk.clone();
    for _ in 0..3 {
        desk.read(API, vec![]);
        assert_eq!(desk.disk, before);
    }
    // The next write has it, with what was found.
    desk.reply(API, &turn, "Half");
    assert_ne!(desk.disk, before);
    let cursor = |desk: &Desk| desk.keeper.group().member(API).unwrap().cursor.clone();
    let now = cursor(&desk);
    desk.restart(false);
    assert_eq!(cursor(&desk), now);
}

/// Rows 5 and 8.
#[test]
fn a_member_out_of_reach_is_asked_in_order_once_it_is_back() {
    let mut desk = Desk::of(&TWO, &[]);
    desk.state(API, State::Away);
    let (first, effects) = desk.send(OWNER, &[API], "First");
    assert_eq!(effects, []);
    let (second, _) = desk.send(OWNER, &[API], "Second");
    assert_eq!(
        desk.shown(&first, API),
        Shown::Queued(Some(Waits::Away)),
        "waits for its host"
    );
    let start = one_start(&desk.state(API, State::Rest));
    let carried: Vec<_> = start.carried.iter().map(|one| &one.entry).collect();
    assert_eq!(carried, [&first, &second]);
    // Its worker restarted in the send, and saw no line: it says so, and the
    // member is free for the next.
    desk.go(Event::Started {
        turn: start.turn.clone(),
        answer: not_confirmed(),
    });
    assert_eq!(desk.shown(&first, API), Shown::NotConfirmed);
    let (third, effects) = desk.send(OWNER, &[API], "Third");
    let next = one_start(&effects);
    assert_eq!(asked(&next), [third.as_str()]);
    // What may have reached it is not told a second time.
    assert_eq!((next.carried.len(), next.left_out), (1, 2));
    // Its line shows up after all: it was read, and the turn is not two.
    desk.read(API, vec![prompt(&start.turn)]);
    assert_eq!(desk.shown(&first, API), Shown::NotConfirmed);
    let found = desk.reply_found(API, &start.turn, "Here");
    desk.read(API, vec![found]);
    assert_eq!(desk.shown(&first, API), Shown::Read);
}

fn asked(start: &Start) -> Vec<&str> {
    let carried = start.carried.iter().filter(|carried| carried.asked);
    carried.map(|carried| carried.entry.as_str()).collect()
}

/// Row 11.
#[test]
fn a_member_not_at_rest_gets_all_it_was_asked_meanwhile_in_one_turn() {
    for why in [
        Why::Working,
        Why::Question,
        Why::Approval,
        Why::Limit,
        Why::LimitUnknown,
        Why::Resuming,
        Why::NoInput,
        Why::Escaped,
        Why::Starting,
        Why::Gone,
    ] {
        let mut desk = Desk::of(&TWO, &["Ana"]);
        let ana = 3;
        let (first, effects) = desk.send(ana, &[API], "The tests too?");
        let start = one_start(&effects);
        // The listing still said it was idle.
        let effects = desk.go(Event::Started {
            turn: start.turn.clone(),
            answer: rejected(why),
        });
        assert_eq!(starts(&effects), [], "{why:?}: tried again at once");
        assert_eq!(desk.shown(&first, API), queued(why));
        let (second, effects) = desk.send(OWNER, &[API], "The server first.");
        assert_eq!(starts(&effects), []);
        let next = one_start(&desk.state(API, State::Rest));
        assert_ne!(next.turn, start.turn);
        assert_eq!(asked(&next), [first.as_str(), second.as_str()]);
        desk.take(&next);
        // What it is asked now waits for its rest, in the next.
        let (_, effects) = desk.send(OWNER, &[API], "And then?");
        assert_eq!(starts(&effects), []);
        let effects = desk.over(API, &next.turn, None);
        assert_eq!(starts(&effects).len(), 1);
    }
}

/// Row 11: a rest told while the answer was on its way is not lost.
#[test]
fn a_rejection_older_than_the_last_word_is_tried_again_once() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, effects) = desk.send(OWNER, &[API], "Now?");
    let start = one_start(&effects);
    desk.not(API, Why::Working);
    desk.state(API, State::Rest);
    let reject = |start: &Start| Event::Started {
        turn: start.turn.clone(),
        answer: rejected(Why::Working),
    };
    let next = one_start(&desk.go(reject(&start)));
    assert_eq!(starts(&desk.go(reject(&next))), []);
}

/// Rows 12, 41 and P11.
#[test]
fn an_answer_given_in_its_own_chat_says_so_without_its_text() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    let (entry, effects) = desk.send(ana, &[API], "How far is it?");
    let start = one_start(&effects);
    desk.take(&start);
    let effects = desk.read(API, vec![elsewhere(&start.turn)]);
    let said = desk.keeper.group().entries.last().unwrap();
    assert!(matches!(said.kind, Kind::Elsewhere(_)));
    assert_eq!((said.size, said.re.as_ref()), (0, Some(&entry)));
    assert!(desk.keeper.group().sees(ana, said));
    assert_eq!(told(&effects), [(ana, Told::Answer)]);
    assert_eq!(desk.shown(&entry, API), Shown::Read);
    desk.over(API, &start.turn, None);
    // No other agent reads of it either.
    let (_, effects) = desk.send(OWNER, &[IOS], "And you?");
    let text = desk.write(&one_start(&effects)).unwrap();
    assert_eq!(find(&text)[0].entries, ["How far is it?", "And you?"]);
}

/// Row 13.
#[test]
fn a_late_result_lands_in_the_turn_that_started_its_job() {
    let mut desk = Desk::of(&TWO, &[]);
    let (first, turn) = desk.working(API, "Run the tests");
    desk.reply(API, &turn, "They are running.");
    desk.over(API, &turn, None);
    let (second, next) = desk.working(API, "And the docs?");
    let (late, _) = desk.reply(API, &turn, "All pass.");
    let (answer, _) = desk.reply(API, &next, "Fine.");
    assert_eq!(desk.entry(&late).re.as_ref(), Some(&first));
    assert_eq!(desk.entry(&answer).re.as_ref(), Some(&second));
    desk.over(API, &next, None);
    // Also when nothing of the group's runs any more.
    desk.reply(API, &turn, "One more.");
    assert_eq!(desk.replies().len(), 4);
}

/// Rows 14 and 18: what goes on is the same turn.
#[test]
fn a_limit_a_restart_and_a_compact_in_a_turn_do_not_end_it() {
    let mut desk = Desk::of(&TWO, &[]);
    let (entry, turn) = desk.working(API, "Go on");
    for why in [
        Why::Limit,
        Why::Resuming,
        Why::Starting,
        Why::Exited,
        Why::NoInput,
        Why::Working,
    ] {
        let effects = desk.not(API, why);
        assert_eq!(starts(&effects), []);
        assert_eq!(desk.shown(&entry, API), Shown::Read, "{why:?}");
        assert_eq!(desk.keeper.group().open_turn(API).unwrap().id, turn);
    }
    desk.reply(API, &turn, "Done");
    desk.over(API, &turn, None);
    assert_eq!(desk.shown(&entry, API), Shown::Read);
    assert_eq!(desk.keeper.group().entries.len(), 2);
}

/// Row 15.
#[test]
fn a_turn_that_ends_without_an_answer_says_so_and_resend_starts_it_again() {
    for why in [Some(Ended::Exited), Some(Ended::Gone), None] {
        let mut desk = Desk::of(&TWO, &[]);
        let (entry, turn) = desk.working(API, "Go on");
        desk.not(API, Why::Exited);
        desk.over(API, &turn, why);
        assert_eq!(desk.shown(&entry, API), Shown::NoAnswer(why));
        assert_eq!(desk.keeper.row(OWNER).no_answer, 1);
        let resend = Event::Resend {
            by: OWNER,
            entry: entry.clone(),
            member: None,
        };
        // Its text is read from the prompt the agent took.
        desk.restart(false);
        desk.not(API, Why::Exited);
        let start = one_start(&desk.go(resend.clone()));
        assert_eq!(start.resume, Some(Resume::Owner));
        assert_eq!(asked(&start), [entry.as_str()]);
        assert!(desk.take(&start).contains("\nGo on\n"));
        assert_eq!(desk.keeper.row(OWNER).no_answer, 0);
        assert_eq!(desk.try_go(resend).unwrap_err(), Refused::Nothing);
        // A word of the first turn still lands, to the same message.
        desk.reply(API, &turn, "Late");
        assert_eq!(desk.replies()[0].re, Some(entry));
    }
}

/// Row 16.
#[test]
fn an_exited_agent_starts_for_the_owner_and_not_for_an_agent() {
    let mut desk = Desk::of(&THREE, &[]);
    desk.not(IOS, Why::Exited);
    let (_, effects) = desk.send(OWNER, &[IOS], "Wake up");
    let start = one_start(&effects);
    assert_eq!(start.resume, Some(Resume::Owner));
    // However slow: it is asked about, never started again.
    desk.go(Event::NoAnswer(Call::Turn(start.turn.clone())));
    let effects = desk.not(IOS, Why::Starting);
    assert!(asks_again(&effects, &start.turn));
    desk.take(&start);
    desk.over(IOS, &start.turn, None);
    desk.not(IOS, Why::Exited);

    let (_, turn) = desk.working(API, "Ask around");
    let (reply, effects) = desk.reply(API, &turn, "@iOS app, how far?");
    assert_eq!(starts(&effects), []);
    // The answer is the owner's too: one alert, to what waits for them.
    assert_eq!(told(&effects), [(OWNER, Told::Held)]);
    assert_eq!(desk.shown(&reply, IOS), Shown::Held(Held::Exited));
    assert_eq!(desk.keeper.group().agent_asks, 0);
    let mut let_through = desk.clone();
    let start = one_start(&let_through.go(Event::Release {
        entry: reply.clone(),
    }));
    assert_eq!(start.resume, Some(Resume::Owner));
    assert!(let_through.ask(&reply, IOS).released_ms.is_some());
    // The owner's next message settles it instead.
    let (_, effects) = desk.send(OWNER, &[IOS], "Leave that");
    let start = one_start(&effects);
    assert_eq!(asked(&start).len(), 1);
    assert_eq!(desk.shown(&reply, IOS), Shown::Not(Dropped::Newer));
    // It reads what was said all the same.
    assert!(
        start
            .carried
            .iter()
            .any(|one| one.entry == reply && !one.asked)
    );
}

/// Row 16: its start fails.
#[test]
fn one_that_would_not_start_is_not_tried_over_and_over() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    desk.not(API, Why::Exited);
    let (entry, effects) = desk.send(OWNER, &[API], "Wake up");
    let fails = |start: &Start| Event::Started {
        turn: start.turn.clone(),
        answer: rejected(Why::Exited),
    };
    assert_eq!(starts(&desk.go(fails(&one_start(&effects)))), []);
    assert_eq!(desk.shown(&entry, API), queued(Why::Exited));
    // Told the same again it is not, nor for a word to someone else.
    for _ in 0..3 {
        assert_eq!(starts(&desk.not(API, Why::Exited)), []);
    }
    desk.send(ana, &[OWNER], "It sleeps");
    let (_, effects) = desk.send(ana, &[IOS], "Are you there?");
    assert_eq!(one_start(&effects).no, IOS);
    // It is tried once more when it stood otherwise, and when someone asks.
    desk.not(API, Why::Starting);
    let start = one_start(&desk.not(API, Why::Exited));
    // Also told so while its start is under way.
    desk.not(API, Why::Exited);
    assert_eq!(starts(&desk.go(fails(&start))), []);
    assert_eq!(starts(&desk.not(API, Why::Exited)), []);
    let (_, effects) = desk.send(ana, &[API], "Please");
    let start = one_start(&effects);
    assert_eq!(asked(&start).len(), 2);
    desk.take(&start);
}

/// Row 16: a message that is nowhere starts nobody, and what an agent asked is
/// not hidden behind it.
#[test]
fn an_agents_ask_behind_one_not_delivered_is_held() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    desk.not(IOS, Why::Working);
    let (_, turn) = desk.working(API, "Ask it");
    let (hers, _) = desk.send(ana, &[IOS], "Hello");
    desk.restart(false);
    desk.not(IOS, Why::Working);
    desk.not(API, Why::Working);
    let (reply, _) = desk.reply(API, &turn, "@iOS app, how far?");
    let effects = desk.not(IOS, Why::Exited);
    assert_eq!(desk.shown(&hers, IOS), Shown::NotDelivered);
    assert_eq!(desk.shown(&reply, IOS), Shown::Held(Held::Exited));
    assert_eq!(told(&effects), [(OWNER, Told::Held)]);
}

/// Row 16: it exits just before the call.
#[test]
fn an_agents_ask_of_one_that_exited_meanwhile_is_held() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, turn) = desk.working(API, "Ask around");
    let (reply, effects) = desk.reply(API, &turn, "@iOS app, how far?");
    let start = one_start(&effects);
    assert_eq!(start.resume, None);
    let effects = desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Exited),
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.shown(&reply, IOS), Shown::Held(Held::Exited));
    assert!(told(&effects).contains(&(OWNER, Told::Held)));
}

/// Rows 16 and 35: agents' long asks before it leave a person's no room, and
/// do not keep it from starting the agent.
#[test]
fn a_persons_ask_starts_an_exited_agent_also_behind_long_ones() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    desk.not(IOS, Why::Working);
    let (_, turn) = desk.working(API, "Ask it");
    let long = format!("@iOS app {}", "x".repeat(MAX_ASKED - 100));
    for _ in 0..3 {
        desk.reply(API, &turn, &long);
    }
    let (hers, _) = desk.send(ana, &[IOS], "Wake up");
    let start = one_start(&desk.not(IOS, Why::Exited));
    assert_eq!(start.resume, Some(Resume::Person));
    assert_eq!(asked(&start), [hers.as_str()]);
    desk.take(&start);
    // It runs now, so the rest is not held as for one that has exited, also
    // when its turn is over before it is told how it stands.
    desk.over(IOS, &start.turn, None);
    let next = one_start(&desk.state(IOS, State::Rest));
    assert_eq!((next.resume, asked(&next).len()), (None, 2));
}

/// Row 17.
#[test]
fn a_clear_moves_to_the_new_conversation_and_nothing_is_asked_again() {
    let mut desk = Desk::of(&TWO, &[]);
    let (old, turn) = desk.working(API, "First");
    desk.over(API, &turn, None);
    let (_, turn) = desk.working(API, "Second");
    desk.over(API, &turn, None);
    // Cleared between writing the prompt and sending it, a reply not read yet.
    let (new, effects) = desk.send(OWNER, &[API], "Third");
    let start = one_start(&effects);
    assert_eq!(start.conversation, "chat-1");
    let mut answer = rejected(Why::Conversation);
    answer.conversation = Some("chat-9".into());
    let effects = desk.go(Event::Started {
        turn: start.turn.clone(),
        answer,
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(reads(&effects).len(), 1);
    // The old one is read to its end first, over two clears.
    let late = desk.reply_found(API, &turn, "Second is done");
    let effects = desk.read(API, vec![late, cleared("chat-8"), cleared("chat-9")]);
    let next = one_start(&effects);
    assert_eq!(next.conversation, "chat-9");
    assert_eq!(asked(&next), [new.as_str()]);
    // All of it is read anew, also what it wrote itself.
    let carried = find(&desk.write(&next).unwrap())[0].entries.clone();
    assert_eq!(carried, ["First", "Second", "Third", "Second is done"]);
    assert_eq!(desk.shown(&old, API), Shown::NoAnswer(None));
    let kinds: Vec<_> = desk
        .keeper
        .group()
        .entries
        .iter()
        .map(|one| &one.kind)
        .collect();
    assert_eq!(
        kinds.iter().filter(|kind| ***kind == Kind::Cleared).count(),
        2
    );
}

/// Row 17: the clear was read before the rejection it caused came.
#[test]
fn a_rejection_for_a_conversation_already_left_is_tried_again_at_once() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, effects) = desk.send(OWNER, &[API], "Go on");
    let start = one_start(&effects);
    desk.read(API, vec![cleared("chat-9")]);
    let effects = desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Conversation),
    });
    assert_eq!(one_start(&effects).conversation, "chat-9");
}

/// Row 11: a worker that gives no reason is not asked at once again.
#[test]
fn a_rejection_without_a_reason_waits() {
    let mut desk = Desk::of(&TWO, &[]);
    let (sent, effects) = desk.send(OWNER, &[API], "Go on");
    let effects = desk.go(Event::Started {
        turn: one_start(&effects).turn,
        answer: vendetta_protocol::rpc::groups::TurnStarted {
            reason: None,
            ..rejected(Why::NoInput)
        },
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.shown(&sent, API), queued(Why::NoInput));
    assert_eq!(starts(&desk.state(API, State::Rest)).len(), 1);
}

/// Row 17: while idle, and in a turn.
#[test]
fn a_clear_ends_the_turn_and_the_next_reads_the_last_twenty_anew() {
    let mut desk = Desk::of(&TWO, &[]);
    for at in 0..30 {
        let (_, turn) = desk.working(IOS, &format!("Message {at}"));
        desk.over(IOS, &turn, None);
    }
    let (entry, turn) = desk.working(API, "Go on");
    desk.read(API, vec![cleared("chat-9")]);
    assert_eq!(
        desk.shown(&entry, API),
        Shown::NoAnswer(Some(Ended::Cleared))
    );
    assert_eq!(desk.keeper.group().open_turn(API), None);
    let (_, effects) = desk.send(OWNER, &[API], "Again");
    let start = one_start(&effects);
    assert_ne!(start.turn, turn);
    assert_eq!((start.carried.len(), start.left_out), (21, 11));
    assert_eq!(asked(&start).len(), 1);
    let text = desk.take(&start);
    assert!(text.contains("\n11 earlier messages are not here.\n"));
    desk.over(API, &start.turn, None);
    // In the same conversation it reads only what is new.
    let (_, effects) = desk.send(OWNER, &[API], "More");
    let start = one_start(&effects);
    assert_eq!((start.carried.len(), start.left_out), (1, 0));
}

/// Row 20.
#[test]
fn a_name_from_before_a_rename_counts_for_turns_begun_under_it() {
    let mut desk = Desk::of(&THREE, &[]);
    let (_, turn) = desk.working(API, "Ask around");
    let rename = |no, name: &str| Event::Rename {
        no,
        name: name.into(),
    };
    desk.go(rename(IOS, "Phone"));
    // Another takes the name it had.
    desk.go(rename(DOCS, "iOS app"));
    let renamed = desk.keeper.group().entries.last().unwrap();
    assert_eq!(
        renamed.kind,
        Kind::Renamed {
            was: "Docs lead".into(),
            name: "iOS app".into()
        }
    );
    let (reply, _) = desk.reply(API, &turn, "@iOS app and @phone and @Docs lead");
    assert_eq!(desk.entry(&reply).to, [IOS, DOCS]);
    desk.over(API, &turn, None);
    let (_, turn) = desk.working(API, "And now?");
    let (reply, _) = desk.reply(API, &turn, "@iOS app");
    assert_eq!(desk.entry(&reply).to, [DOCS]);
    // Equal names take a number.
    desk.go(rename(API, "PHONE"));
    assert_eq!(desk.keeper.group().member(API).unwrap().name, "PHONE 2");
}

/// Rows 20 and P3: so it is with a person's name and the owner's.
#[test]
fn a_persons_name_from_before_counts_too() {
    let mut desk = Desk::of(&TWO, &["Ana", "Ben"]);
    let (ana, ben) = (3, 4);
    let (_, turn) = desk.working(API, "Ask around");
    let rename = |no, name: &str| Event::Rename {
        no,
        name: name.into(),
    };
    desk.go(rename(ana, "Anna"));
    desk.go(rename(OWNER, "Eleanor"));
    desk.go(rename(ben, "Nora"));
    let named = |text: &str| desk.keeper.group().named(API, Some(&turn), text);
    assert_eq!(named("@Ana, @Anna"), [ana]);
    assert_eq!(named("@Nora, @Eleanor"), [OWNER]);
    assert_eq!(desk.keeper.group().named(API, None, "@Nora, @Ana"), [ben]);
}

/// An agent repeats a name with the marks its prompts have in it, those of its
/// own harness.
#[test]
fn a_mark_repeated_from_a_prompt_is_no_part_of_a_name() {
    let mut desk = Desk::of(&["Backend API", "Orchestrate", "Fix @mentions"], &[]);
    desk.changed(|group| group.members[0].harness = "omp".into());
    desk.state(API, State::Rest);
    let (_, effects) = desk.send(OWNER, &[API], "Ask them");
    let start = one_start(&effects);
    let prompt = desk.write(&start).unwrap();
    assert!(
        prompt.contains("\"O\\rchestrate\", \"Fix \\@mentions\""),
        "{prompt}"
    );
    let named = |text| desk.keeper.group().named(API, Some(&start.turn), text);
    assert_eq!(named("\\@O\\rchestrate and \\@Fix \\@mentions"), [2, 3]);
    assert_eq!(named("@Orchestrate and @Fix @mentions"), [2, 3]);
    assert!(named("mail me\\@Orchestrate").is_empty());
}

/// Row 21.
#[test]
fn a_member_whose_chat_is_deleted_leaves_and_what_it_wrote_stays() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, turn) = desk.working(API, "Go on");
    desk.reply(API, &turn, "Half");
    let (waits, _) = desk.send(OWNER, &[API, IOS], "And then?");
    desk.go(Event::Gone {
        no: API,
        why: Why::Gone,
        to: None,
    });
    let group = desk.keeper.group();
    assert_eq!(group.agents().count(), 1);
    assert_eq!(desk.replies().len(), 1);
    let left = group.entries.last().unwrap();
    let why = Some(Why::Gone);
    assert_eq!(
        (left.from, &left.kind),
        (API, &Kind::Left { why, to: None })
    );
    assert_eq!(desk.shown(&waits, API), Shown::Not(Dropped::Left));
    assert!(!desk.ask(&waits, API).counts);
    // One its worker no longer knows does too.
    let (_, effects) = desk.send(OWNER, &[IOS], "Are you there?");
    assert_eq!(starts(&effects), []);
    let turn = desk.keeper.group().open_turn(IOS).unwrap().id.clone();
    desk.go(Event::Started {
        turn,
        answer: rejected(Why::NotMember),
    });
    assert_eq!(desk.keeper.group().agents().count(), 0);
}

/// Row 37: it says where the agent runs now, and gives it nothing more.
#[test]
fn a_member_that_runs_elsewhere_leaves() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, turn) = desk.working(API, "Go on");
    let (waits, _) = desk.send(OWNER, &[API], "And then?");
    let there = Place::Sandbox {
        worker: None,
        name: "shop".into(),
        created_ms: 1,
    };
    let effects = desk.go(Event::Gone {
        no: API,
        why: Why::Place,
        to: Some(there.clone()),
    });
    assert_eq!(effects, [Effect::Leave { no: API }]);
    let left = desk.keeper.group().entries.last().unwrap();
    let kind = Kind::Left {
        why: Some(Why::Place),
        to: Some(there),
    };
    assert_eq!((left.from, &left.kind), (API, &kind));
    assert_eq!(desk.shown(&waits, API), Shown::Not(Dropped::Left));
    desk.restart(true);
    let late = desk.keeper.group().turn(&turn).unwrap().state;
    assert_eq!(late, TurnState::Over(Some(Ended::Left)));
    assert_eq!(desk.go(Event::Linked), []);
}

/// Row 22: removed while its turn is on its way, which it may have taken.
#[test]
fn one_removed_as_it_is_asked_may_have_read_it() {
    let mut desk = Desk::of(&TWO, &[]);
    let (sent, effects) = desk.send(OWNER, &[API], "Go on");
    let start = one_start(&effects);
    desk.go(Event::Remove { by: OWNER, no: API });
    let ended = Shown::NoAnswer(Some(Ended::Left));
    assert_eq!(desk.shown(&sent, API), ended);
    desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::NotMember),
    });
    assert_eq!(desk.shown(&sent, API), ended);
    // It was said here: the others read it.
    let (_, effects) = desk.send(OWNER, &[IOS], "And you?");
    let start = one_start(&effects);
    assert_eq!(start.carried[0].entry, sent);
}

/// Rows 22 and 23.
#[test]
fn a_removed_members_replies_stay_in_its_chat_and_added_again_it_is_another() {
    let mut desk = Desk::of(&TWO, &[]);
    let (first, turn) = desk.working(API, "Go on");
    let (waits, _) = desk.send(OWNER, &[API], "And then?");
    desk.go(Event::More { no: API });
    let late = desk.reply_found(API, &turn, "Done");
    let late = desk.reads(API, vec![late]);
    let effects = desk.go(Event::Remove { by: OWNER, no: API });
    assert!(effects.contains(&Effect::Leave { no: API }));
    assert_eq!(desk.go(late), []);
    assert_eq!(desk.replies().len(), 0);
    assert_eq!(desk.shown(&waits, API), Shown::Not(Dropped::Removed));
    assert_eq!(desk.shown(&first, API), Shown::NoAnswer(Some(Ended::Left)));

    let (done, _) = desk.try_go(Event::Number).unwrap();
    assert_eq!(done, Done::Number(3));
    let again = Joining {
        no: 3,
        ..joining(API, "Backend API")
    };
    desk.go(Event::Join(Box::new(again.clone())));
    let effects = desk.state(3, State::Rest);
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.keeper.group().member(3).unwrap().name, "Backend API");
    // It is in it once, and a number is given once.
    let twice = desk.try_go(Event::Join(Box::new(again.clone())));
    assert_eq!(twice.unwrap_err(), Refused::Already);
    let resend = Event::Resend {
        by: OWNER,
        entry: first,
        member: None,
    };
    assert_eq!(desk.try_go(resend).unwrap_err(), Refused::Nothing);
}

/// Row 25.
#[test]
fn agents_that_ask_each_other_are_held_after_six() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    let (_, mut turn) = desk.working(API, "Start");
    let (mut no, mut asked) = (API, 0);
    let held = loop {
        let other = API + IOS - no;
        let name = desk.keeper.group().member(other).unwrap().name.clone();
        let (reply, effects) = desk.reply(no, &turn, &format!("@{name}, your turn"));
        desk.over(no, &turn, None);
        // Nobody else's message starts the count again, nor a restart.
        if asked == 3 {
            desk.restart(true);
            for no in [API, IOS] {
                desk.state(no, State::Rest);
                desk.read(no, vec![]);
            }
            desk.send(ana, &[ana, OWNER], "Look at them go");
        }
        let start = match starts(&effects).as_slice() {
            [start] => start.clone(),
            _ if asked == 3 => unreachable!("started before the restart"),
            _ => break reply,
        };
        desk.take(&start);
        (no, turn, asked) = (other, start.turn, asked + 1);
    };
    assert_eq!(asked, 6);
    let other = API + IOS - no;
    assert_eq!(desk.shown(&held, other), Shown::Held(Held::Agents));
    assert_eq!(desk.keeper.row(OWNER).held_agents, 1);

    // Let through, that one goes and no more.
    let start = one_start(&desk.go(Event::Release { entry: held }));
    desk.take(&start);
    let name = desk.keeper.group().member(no).unwrap().name.clone();
    let (reply, _) = desk.reply(other, &start.turn, &format!("@{name} again"));
    assert_eq!(desk.shown(&reply, no), Shown::Held(Held::Agents));
    desk.over(other, &start.turn, None);
    // The owner's note to a person counts for nothing; a message does.
    desk.send(OWNER, &[ana], "Look at that");
    assert_eq!(desk.keeper.group().agent_asks, 6);
    desk.send(OWNER, &[no], "Go on");
    assert_eq!(desk.keeper.group().agent_asks, 0);
    assert_eq!(desk.shown(&reply, no), Shown::Not(Dropped::Newer));
}

/// Row 25: one asks all, and a Resend in between.
#[test]
fn a_resend_neither_counts_nor_starts_the_count_again() {
    let names: Vec<String> = (1..=8).map(|no| format!("Agent {no}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut desk = Desk::of(&names, &[]);
    let (_, turn) = desk.working(1, "Ask all");
    let all: String = names.iter().map(|name| format!("@{name} ")).collect();
    let (reply, effects) = desk.reply(1, &turn, &all);
    assert_eq!(desk.entry(&reply).to, (2..=8).collect::<Vec<No>>());
    assert_eq!(starts(&effects).len(), 6);
    assert_eq!(desk.shown(&reply, 8), Shown::Held(Held::Agents));
    let start = starts(&effects).remove(0);
    desk.take(&start);
    desk.over(start.no, &start.turn, Some(Ended::Exited));
    let effects = desk.go(Event::Resend {
        by: OWNER,
        entry: reply.clone(),
        member: Some(start.no),
    });
    let again = one_start(&effects);
    assert_eq!(again.resume, Some(Resume::Owner));
    assert_eq!(desk.keeper.group().agent_asks, 6);
    desk.take(&again);
    let (more, _) = desk.reply(again.no, &again.turn, "@Agent 1?");
    assert_eq!(desk.shown(&more, 1), Shown::Held(Held::Agents));
}

/// Row 27: whatever stands when all is stopped.
#[test]
fn a_stop_drops_what_waits_and_ends_what_runs() {
    let mut desk = Desk::of(&THREE, &["Ana"]);
    let ana = 4;
    let (_, turn) = desk.working(API, "Go on");
    let (sent, effects) = desk.send(OWNER, &[IOS], "You too");
    let start = one_start(&effects);
    let (waits, _) = desk.send(OWNER, &[API, IOS], "And then?");
    let effects = desk.go(Event::Stop {
        by: ana,
        member: None,
    });
    assert_eq!(stops(&effects), [API, IOS]);
    let stopped = desk.keeper.group().entries.last().unwrap();
    assert_eq!((stopped.from, &stopped.kind), (ana, &Kind::Stopped));
    assert_eq!(stopped.to, [API, IOS]);
    for no in [API, IOS] {
        assert_eq!(desk.shown(&waits, no), Shown::Not(Dropped::Stopped));
    }
    // The stop came before the turn did: it never starts.
    desk.go(Event::Stopped {
        turn: start.turn.clone(),
        over: true,
    });
    let effects = desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Stopped),
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.shown(&sent, IOS), Shown::Not(Dropped::Stopped));
    // It sits at an approval and ends later. What it still says asks nobody.
    desk.go(Event::Stopped {
        turn: turn.clone(),
        over: false,
    });
    desk.not(API, Why::Approval);
    assert!(desk.keeper.stands_now()[0].stops);
    assert!(stops(&desk.not(API, Why::Working)).is_empty());
    let (late, effects) = desk.reply(API, &turn, "@iOS app @Docs lead go");
    assert_eq!(
        (desk.entry(&late).asks.len(), starts(&effects)),
        (0, vec![])
    );
    desk.over(API, &turn, None);
    let ended = desk.keeper.group().turn(&turn).unwrap().state;
    assert_eq!(ended, TurnState::Over(Some(Ended::Stopped)));
    // Again it does nothing, and says nothing.
    let entries = desk.keeper.group().entries.len();
    desk.go(Event::Stop {
        by: OWNER,
        member: None,
    });
    assert_eq!(desk.keeper.group().entries.len(), entries);
    // A turn begun after it may ask again.
    desk.state(API, State::Rest);
    let (_, effects) = desk.send(ana, &[API], "One more thing");
    let start = one_start(&effects);
    desk.take(&start);
    let (_, effects) = desk.reply(API, &start.turn, "@Docs lead?");
    assert_eq!(starts(&effects).len(), 1);
}

/// Row 27: its turn is over, and what it started in the background is not.
#[test]
fn a_stop_after_a_turn_is_over_keeps_its_late_word_from_asking() {
    for member in [None, Some(API)] {
        let mut desk = Desk::of(&TWO, &[]);
        let (_, turn) = desk.working(API, "Run the tests");
        desk.reply(API, &turn, "They are running.");
        desk.over(API, &turn, None);
        desk.go(Event::Stop { by: OWNER, member });
        let (late, effects) = desk.reply(API, &turn, "All pass. @iOS app, go on");
        assert_eq!(desk.entry(&late).to, [IOS]);
        assert_eq!(
            (desk.entry(&late).asks.len(), starts(&effects)),
            (0, vec![])
        );
    }
}

/// Row 27: a stop no one heard is asked for again, and one that came too late
/// ends the turn all the same.
#[test]
fn a_stop_is_given_until_the_members_worker_knows_of_it() {
    let mut desk = Desk::of(&TWO, &[]);
    let (entry, effects) = desk.send(OWNER, &[API], "Go on");
    let start = one_start(&effects);
    let stop = Event::Stop {
        by: OWNER,
        member: Some(API),
    };
    assert_eq!(stops(&desk.go(stop)), [API]);
    desk.go(Event::NoAnswer(Call::Stop(start.turn.clone())));
    assert_eq!(stops(&desk.state(API, State::Rest)), [API]);
    desk.restart(false);
    let effects = desk.state(API, State::Rest);
    assert_eq!(stops(&effects), [API]);
    assert!(asks_again(&effects, &start.turn));
    desk.go(Event::Started {
        turn: start.turn.clone(),
        answer: taken(),
    });
    assert_eq!(desk.shown(&entry, API), Shown::Read);
    desk.over(API, &start.turn, None);
    let ended = Shown::NoAnswer(Some(Ended::Stopped));
    assert_eq!(desk.shown(&entry, API), ended);
    assert!(!desk.ask(&entry, API).counts, "nobody waits for it");
}

/// Row 27: one member's turn stopped alone.
#[test]
fn one_turn_is_stopped_alone_and_what_waits_goes_on() {
    let mut desk = Desk::of(&TWO, &[]);
    let (_, turn) = desk.working(API, "Go on");
    let (_, other) = desk.working(IOS, "You too");
    let (waits, _) = desk.send(OWNER, &[API], "And then?");
    let effects = desk.go(Event::Stop {
        by: OWNER,
        member: Some(API),
    });
    assert_eq!(stops(&effects), [API]);
    let start = one_start(&desk.over(API, &turn, Some(Ended::Stopped)));
    assert_eq!(asked(&start), [waits.as_str()]);
    assert_eq!(desk.keeper.group().open_turn(IOS).unwrap().id, other);
}

/// Rows 27 and 42.
#[test]
fn a_message_cancelled_before_anyone_took_it_is_in_nobodys_context() {
    let mut desk = Desk::of(&THREE, &[]);
    desk.not(API, Why::Working);
    desk.not(IOS, Why::Working);
    let (alone, _) = desk.send(OWNER, &[API], "Never mind this");
    let (both, effects) = desk.send(OWNER, &[API, DOCS], "Read this");
    let start = one_start(&effects);
    desk.take(&start);
    let cancel = |entry: &str| Event::Cancel {
        by: OWNER,
        entry: entry.into(),
        member: None,
    };
    desk.go(cancel(&alone));
    assert_eq!(desk.shown(&alone, API), Shown::Not(Dropped::Cancelled));
    assert_eq!(desk.try_go(cancel(&alone)).unwrap_err(), Refused::Nothing);
    // One of two took the other: it is cancelled for the second alone, and is
    // read as any message.
    assert_eq!(start.no, DOCS);
    desk.go(cancel(&both));
    assert_eq!(desk.shown(&both, API), Shown::Not(Dropped::Cancelled));
    let (_, effects) = desk.send(OWNER, &[IOS], "What now?");
    assert_eq!(starts(&effects), []);
    let start = one_start(&desk.state(IOS, State::Rest));
    assert_eq!(
        find(&desk.write(&start).unwrap())[0].entries,
        ["Read this", "What now?"]
    );
    assert_eq!(start.left_out, 0);
}

/// Row 28.
#[test]
fn a_text_that_cannot_be_read_is_said_or_waited_for() {
    let mut desk = Desk::of(&THREE, &[]);
    let (_, turn) = desk.working(API, "Ask them");
    let (reply, effects) = desk.reply(API, &turn, "@iOS app, how far?");
    desk.over(API, &turn, None);
    let start = one_start(&effects);
    let record = desk
        .records
        .keys()
        .find(|key| key.starts_with("reply"))
        .cloned();
    let record = record.unwrap();
    let kept = desk.records.remove(&record).unwrap();
    // The one it is asked: nothing is sent, and it waits for the host.
    assert_eq!(desk.write(&start).unwrap_err(), [reply.as_str()]);
    let mut away = desk.clone();
    let unwritten = |unread| Event::Unwritten {
        turn: start.turn.clone(),
        entries: vec![(reply.clone(), unread)],
    };
    assert_eq!(starts(&away.go(unwritten(Unread::Now))), []);
    assert_eq!(away.shown(&reply, IOS), Shown::Queued(Some(Waits::Away)));
    away.records.insert(record, kept);
    let next = one_start(&away.go(Event::Linked));
    away.take(&next);
    // Gone, it is not asked, and says why; what is behind it goes.
    desk.go(unwritten(Unread::Gone));
    assert_eq!(desk.shown(&reply, IOS), Shown::Not(Dropped::Gone));
    let (_, effects) = desk.send(OWNER, &[IOS], "Go on");
    let text = desk.write(&one_start(&effects)).unwrap();
    assert!(text.contains("\n1 message could not be read.\n"), "{text}");
    assert_eq!(find(&text)[0].entries, ["Ask them", "Go on"]);
}

/// Row 28: a message whose prompt is on a host that is away goes by itself
/// once that is back: it is not said to be lost.
#[test]
fn a_message_on_a_host_that_is_away_waits_for_it() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    let (hers, effects) = desk.send(ana, &[API, IOS], "Both of you");
    for start in starts(&effects) {
        desk.take(&start);
        desk.over(start.no, &start.turn, None);
    }
    desk.restart(false);
    desk.state(IOS, State::Rest);
    let resend = Event::Resend {
        by: ana,
        entry: hers.clone(),
        member: Some(IOS),
    };
    let unwritten = |start: Start, why| Event::Unwritten {
        turn: start.turn,
        entries: vec![(hers.clone(), why)],
    };
    let start = one_start(&desk.go(resend.clone()));
    desk.go(unwritten(start, Unread::Now));
    assert_eq!(desk.shown(&hers, IOS), Shown::Queued(Some(Waits::Away)));
    // It is back, and its prompts are gone: whoever wrote it may still have it.
    let start = one_start(&desk.go(Event::Linked));
    assert_eq!(starts(&desk.go(unwritten(start, Unread::Gone))), []);
    assert_eq!(desk.shown(&hers, IOS), Shown::NotDelivered);
    assert_eq!(starts(&desk.go(Event::Linked)), []);
    // With nobody to ask for it, that is said, and not tried for ever.
    desk.go(Event::Remove { by: OWNER, no: ana });
    assert_eq!(desk.shown(&hers, IOS), Shown::Not(Dropped::Removed));
}

/// Row 28: a message is read from any prompt that carried it.
#[test]
fn a_message_is_read_back_from_each_prompt_that_asked_it() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    desk.not(API, Why::Working);
    let (first, _) = desk.send(3, &[API], "  > quoted\n@src/main.rs");
    let (second, _) = desk.send(OWNER, &[API, IOS], "Both of you\n");
    for no in [API, IOS] {
        if let [start] = starts(&desk.state(no, State::Rest)).as_slice() {
            desk.take(start);
        }
    }
    let start = desk.keeper.group().open_turn(IOS).unwrap().id.clone();
    desk.over(IOS, &start, None);
    desk.texts.clear();
    assert_eq!(desk.text(&first).unwrap(), "  > quoted\n@src/main.rs");
    assert_eq!(desk.text(&second).unwrap(), "Both of you\n");
}

/// Row 1, as far as it is decided here: a message's files are kept while an
/// agent it asks is still to take them, whoever else has.
#[test]
fn files_are_kept_until_every_agent_has_them() {
    let mut desk = Desk::of(&TWO, &[]);
    desk.not(IOS, Why::Working);
    let file = File {
        id: "upload-1".into(),
        name: "Plan (final).pdf".into(),
        bytes: 9,
    };
    let send = |file: &File| Event::Send {
        by: OWNER,
        send: "with-a-file".into(),
        to: vec![API, IOS],
        re: None,
        size: Size::of("Look"),
        files: vec![file.clone()],
    };
    let kept = |desk: &Desk| {
        desk.keeper
            .keeps()
            .map(|one| one.id.clone())
            .collect::<Vec<_>>()
    };
    let (sent, effects) = desk.sent(send(&file), "Look").unwrap();
    let start = one_start(&effects);
    let written = start.write(|entry| desk.text(entry), |_| String::new());
    assert!(written.unwrap().files == [(0, file.clone())]);
    desk.take(&start);
    assert_eq!(kept(&desk), [sent.as_str()]);
    desk.restart(false);
    assert_eq!(kept(&desk), [sent.as_str()]);
    let start = one_start(&desk.state(IOS, State::Rest));
    assert_eq!(kept(&desk), [sent.as_str()]);
    // Nobody saw it taken: it may be sent once more.
    desk.go(Event::Started {
        turn: start.turn.clone(),
        answer: not_confirmed(),
    });
    assert_eq!(kept(&desk), [sent.as_str()]);
    desk.read(IOS, vec![prompt(&start.turn)]);
    assert!(kept(&desk).is_empty());
}

/// Row 30.
#[test]
fn a_deleted_group_ends_each_membership() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    desk.working(API, "Go on");
    let effects = desk.keeper.delete();
    assert_eq!(
        effects,
        [Effect::Leave { no: API }, Effect::Leave { no: IOS }]
    );
}

/// Row 32.
#[test]
fn two_groups_ask_one_agent_one_after_the_other() {
    let mut one = Desk::of(&["Backend API"], &[]);
    let mut other = Desk::of(&["Backend API"], &[]);
    let (_, turn) = one.working(API, "From here");
    let (entry, effects) = other.send(OWNER, &[API], "And from there");
    let start = one_start(&effects);
    other.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Working),
    });
    assert_eq!(other.shown(&entry, API), queued(Why::Working));
    one.reply(API, &turn, "Here");
    one.over(API, &turn, None);
    let start = one_start(&other.state(API, State::Rest));
    other.take(&start);
    other.reply(API, &start.turn, "There");
    assert_eq!((one.replies().len(), other.replies().len()), (1, 1));
}

/// Row 33.
#[test]
fn time_goes_on_when_the_clock_steps_back() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    let ana = 3;
    let (_, turn) = desk.working(API, "First");
    desk.ms -= 3_600_000;
    let (late, _) = desk.reply(API, &turn, "@iOS app");
    desk.over(API, &turn, None);
    let start = desk.keeper.group().open_turn(IOS).unwrap().id.clone();
    let (next, _) = desk.send(OWNER, &[API], "Second");
    let times: Vec<i64> = [&late, &next].map(|entry| desk.entry(entry).at_ms).to_vec();
    assert!(times[0] < times[1]);
    assert!(desk.keeper.group().turn(&start).unwrap().at_ms > times[0]);
    // A person's messages in a minute are counted by the clock there is.
    for at in 0..PERSON_MINUTE {
        desk.send(ana, &[OWNER], &format!("Note {at}"));
    }
    let more = desk.try_send(ana, &[OWNER], "One more");
    assert_eq!(more.unwrap_err(), Refused::TooFast);
    desk.ms += 60_000;
    desk.send(ana, &[OWNER], "One more");
    desk.ms -= 7_200_000;
    desk.send(ana, &[OWNER], "And back again");
}

/// Row 35.
#[test]
fn a_message_too_long_is_refused_and_a_long_reply_is_cut_for_whom_it_asks() {
    let mut desk = Desk::of(&TWO, &[]);
    let breaks = "\n".repeat(MAX_ASKED);
    let over = desk.try_send(OWNER, &[API], &breaks).unwrap_err();
    let Refused::TooLong(over) = over else {
        panic!("{over:?}")
    };
    // Shorter by what it says, it goes.
    let fits = "\n".repeat(MAX_ASKED - over);
    let (_, effects) = desk.send(OWNER, &[API], &fits);
    let start = one_start(&effects);
    desk.take(&start);
    let long = format!("@iOS app {}", "Long answer. ".repeat(4_000));
    let (reply, effects) = desk.reply(API, &start.turn, &long);
    let asks = one_start(&effects);
    let text = desk.write(&asks).unwrap();
    assert!(text.contains(", cut here:\n"));
    let carried = find(&text)[0].entries.last().unwrap().clone();
    assert!(long.starts_with(&carried) && quoted_len(&carried) <= MAX_ASKED);
    assert!(desk.ask(&reply, IOS).cut);
    desk.take(&asks);
    desk.over(IOS, &asks.turn, None);
    // Nothing behind them is stuck.
    let (next, effects) = desk.send(OWNER, &[IOS], "Go on");
    assert_eq!(asked(&one_start(&effects)), [next.as_str()]);
    assert!(!desk.ask(&next, IOS).cut);
}

/// Row 35: whole messages that do not fit in one turn go in the next, the
/// owner's first, then in order.
#[test]
fn what_does_not_fit_waits_for_the_next_turn() {
    let mut desk = Desk::of(&TWO, &["Ana"]);
    desk.not(API, Why::Working);
    let big = "x".repeat(20_000);
    let hers: Vec<String> = (0..3).map(|_| desk.send(3, &[API], &big).0).collect();
    let (mine, _) = desk.send(OWNER, &[API], &big);
    let start = one_start(&desk.state(API, State::Rest));
    assert_eq!(asked(&start), [&hers[0], &hers[1], &mine]);
    // Neither is it read beside them: it comes.
    assert_eq!(start.carried.len(), 3);
    desk.take(&start);
    let start = one_start(&desk.over(API, &start.turn, None));
    assert_eq!(asked(&start), [&hers[2]]);
    assert_eq!(start.carried[0].from, From::Person("Ana".into()));
}
