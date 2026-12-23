//! What clients show: the group's row and its strip, how each member stands,
//! and what changed.

use crate::desk::*;
use vendetta_groups::*;
use vendetta_protocol::rpc::groups::Why;

const AGENTS: [&str; 3] = ["Backend API", "iOS app", "Docs lead"];
const ANA: No = 4;

fn since(why: Why, since_ms: i64) -> State {
    State::Not {
        why,
        resets_ms: None,
        since_ms: Some(since_ms),
    }
}

fn row(desk: &Desk) -> Row {
    desk.keeper.row(OWNER)
}

fn word(desk: &Desk, no: No) -> Word {
    let stands = desk.keeper.stands_now();
    stands
        .into_iter()
        .find(|stand| stand.no == no)
        .unwrap()
        .word
}

#[test]
fn the_sign_is_the_first_that_is_true() {
    let mut desk = Desk::of(&AGENTS, &[]);
    let ready = row(&desk);
    assert_eq!((ready.sign, ready.section), (Sign::Ready, Section::Review));
    assert_eq!((ready.members, ready.working, ready.wait), (3, 0, None));
    for no in [API, IOS, DOCS] {
        desk.working(no, "Go on");
    }
    let works = row(&desk);
    assert_eq!(
        (works.sign, works.section),
        (Sign::Working, Section::Working)
    );
    assert_eq!(works.working, 3);
    let begun = desk.keeper.group().turns[0].at_ms;
    assert_eq!(works.working_ms, Some(begun));
    desk.not(API, Why::Limit);
    let limited = row(&desk);
    // Never under Needs you for that: another works.
    assert_eq!(
        (limited.sign, limited.section),
        (Sign::Limit, Section::Working)
    );
    assert_eq!((limited.limited, limited.working), (1, 2));
    desk.state(IOS, since(Why::Question, 5_000));
    let asks = row(&desk);
    assert_eq!(
        (asks.sign, asks.section),
        (Sign::Question, Section::NeedsYou)
    );
    desk.state(DOCS, since(Why::Approval, 9_000));
    let approves = row(&desk);
    assert_eq!(approves.sign, Sign::Approval);
    assert_eq!((approves.approvals, approves.questions), (1, 1));
    // The longest wait is another's than the sign.
    let wait = Wait::Card {
        no: IOS,
        since_ms: 5_000,
    };
    assert_eq!(approves.wait, Some(wait));
}

#[test]
fn only_what_a_member_does_for_the_group_counts() {
    let mut desk = Desk::of(&AGENTS, &[]);
    for why in [Why::Working, Why::Question, Why::Approval, Why::Exited] {
        desk.not(API, why);
        assert_eq!(word(&desk, API), Word::Ready);
        assert_eq!(row(&desk).sign, Sign::Ready);
    }
    // But a limit, wherever it was reached.
    desk.not(API, Why::LimitUnknown);
    assert_eq!(word(&desk, API), Word::Limit);
    let limited = row(&desk);
    assert_eq!(
        (limited.sign, limited.section),
        (Sign::Limit, Section::Review)
    );
    desk.state(API, State::Away);
    assert_eq!(word(&desk, API), Word::Away);
    assert_eq!(row(&desk).sign, Sign::Ready);
}

#[test]
fn an_ask_behind_a_busy_member_works_and_one_behind_a_limit_does_not() {
    let mut desk = Desk::of(&AGENTS, &[]);
    let busy = [
        Why::Working,
        Why::Question,
        Why::Approval,
        Why::Resuming,
        Why::Starting,
        Why::NoInput,
    ];
    desk.not(API, Why::Working);
    let (ask, _) = desk.send(OWNER, &[API], "Later");
    for why in busy {
        desk.not(API, why);
        let waits = Waits::For {
            why,
            resets_ms: None,
        };
        assert_eq!(desk.shown(&ask, API), Shown::Queued(Some(waits)));
        let row = row(&desk);
        assert_eq!((row.sign, row.section), (Sign::Working, Section::Working));
        assert_eq!((row.queued, row.queued_busy, row.working), (1, 1, 0));
    }
    let limit = State::Not {
        why: Why::Limit,
        resets_ms: Some(77),
        since_ms: None,
    };
    desk.state(API, limit);
    let waits = Waits::For {
        why: Why::Limit,
        resets_ms: Some(77),
    };
    assert_eq!(desk.shown(&ask, API), Shown::Queued(Some(waits)));
    let limited = row(&desk);
    assert_eq!(
        (limited.sign, limited.section),
        (Sign::Limit, Section::Review)
    );
    assert_eq!((limited.queued, limited.queued_busy), (1, 0));
    desk.state(API, State::Away);
    assert_eq!(desk.shown(&ask, API), Shown::Queued(Some(Waits::Away)));
    let away = row(&desk);
    assert_eq!((away.sign, away.section), (Sign::Ready, Section::Review));
    assert_eq!((away.queued, away.queued_busy), (1, 0));
}

#[test]
fn no_answer_counts_agents_whose_newest_ask_of_the_reader_has_none() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    let (first, effects) = desk.send(OWNER, &[API, IOS], "Both of you");
    for start in starts(&effects) {
        desk.take(&start);
        desk.over(start.no, &start.turn, None);
    }
    let shown = desk.ask(&first, API);
    assert_eq!((shown.shown, shown.counts), (Shown::NoAnswer(None), true));
    assert_eq!(row(&desk).no_answer, 2);
    assert_eq!(desk.keeper.row(ANA).no_answer, 0);
    // Written to again, it stays as history.
    let (_, turn) = desk.working(API, "And now?");
    let shown = desk.ask(&first, API);
    assert_eq!((shown.shown, shown.counts), (Shown::NoAnswer(None), false));
    assert!(desk.ask(&first, IOS).counts);
    assert_eq!(row(&desk).no_answer, 1);
    desk.reply(API, &turn, "Now it is");
    desk.over(API, &turn, None);
    // Ana's own count is hers alone.
    let (hers, effects) = desk.send(ANA, &[API], "And mine?");
    let start = one_start(&effects);
    desk.take(&start);
    desk.over(API, &start.turn, Some(Ended::Exited));
    assert_eq!(desk.shown(&hers, API), Shown::NoAnswer(Some(Ended::Exited)));
    assert_eq!(row(&desk).no_answer, 1);
    assert_eq!(desk.keeper.row(ANA).no_answer, 1);
    // Resent, it is on its way.
    let effects = desk.go(Event::Resend {
        by: OWNER,
        entry: first.clone(),
        member: None,
    });
    assert_eq!(one_start(&effects).no, IOS);
    assert_eq!(desk.shown(&first, IOS), Shown::Queued(None));
    assert_eq!(row(&desk).no_answer, 0);
}

#[test]
fn a_stopped_turn_is_no_missing_answer() {
    let mut desk = Desk::of(&AGENTS, &[]);
    let (ask, turn) = desk.working(API, "Go on");
    desk.go(Event::Stop {
        by: OWNER,
        member: None,
    });
    desk.over(API, &turn, Some(Ended::Stopped));
    let shown = desk.ask(&ask, API);
    assert_eq!(shown.shown, Shown::NoAnswer(Some(Ended::Stopped)));
    assert!(!shown.counts);
    assert_eq!(row(&desk).no_answer, 0);
}

#[test]
fn a_member_says_whom_it_works_for_and_that_it_is_being_stopped() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    desk.not(API, Why::Working);
    desk.send(ANA, &[API], "One");
    desk.send(OWNER, &[API], "Two");
    desk.send(ANA, &[API], "Three");
    let start = one_start(&desk.state(API, State::Rest));
    assert_eq!(word(&desk, API), Word::Ready);
    desk.take(&start);
    let stand = desk.keeper.stands_now().remove(0);
    let turn = desk.keeper.group().turn(&start.turn).unwrap();
    assert_eq!(stand.since_ms, Some(turn.at_ms));
    assert_eq!(stand.asked_by, [ANA, OWNER]);
    assert!(!stand.stops);
    desk.not(API, Why::Approval);
    desk.go(Event::Stop {
        by: ANA,
        member: Some(API),
    });
    let stand = desk.keeper.stands_now().remove(0);
    assert_eq!(stand.word, Word::Approval);
    assert!(stand.stops);
}

#[test]
fn a_persons_held_message_waits_for_the_owner_and_agents_do_not() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    // Three of hers each ask three; the seventh is past her count.
    let mut held = None;
    for _ in 0..7 {
        desk.ms += 60_000;
        let (entry, effects) = desk.send(ANA, &[API, IOS, DOCS], "Look");
        for start in starts(&effects) {
            desk.take(&start);
            desk.reply(start.no, &start.turn, "Looked");
            desk.over(start.no, &start.turn, None);
        }
        held = Some(entry);
    }
    let held = held.unwrap();
    let asks = desk.keeper.asks(desk.entry(&held));
    let held_asks = |shown: &AskShown| shown.shown == Shown::Held(Held::Person);
    assert_eq!(asks.iter().filter(|one| held_asks(one)).count(), 1);
    let shown = row(&desk);
    assert_eq!(
        (shown.sign, shown.section),
        (Sign::Question, Section::NeedsYou)
    );
    assert_eq!(
        (shown.held_people, shown.held_agents, shown.questions),
        (1, 0, 0)
    );
    let wait = Wait::Held {
        entry: held.clone(),
        since_ms: desk.entry(&held).at_ms,
    };
    assert_eq!(shown.wait, Some(wait));
    let effects = desk.go(Event::Release { entry: held });
    let shown = row(&desk);
    assert_eq!((shown.held_people, shown.section), (0, Section::Working));
    let start = one_start(&effects);
    desk.take(&start);
    desk.reply(start.no, &start.turn, "Looked");
    desk.over(start.no, &start.turn, None);

    // What an agent asks one that has exited waits too, but not as hers does.
    let (_, turn) = desk.working(IOS, "Go on");
    desk.not(API, Why::Exited);
    desk.reply(IOS, &turn, "@Backend API, can you?");
    desk.over(IOS, &turn, None);
    let row = row(&desk);
    assert_eq!((row.held_people, row.held_agents, row.wait), (0, 1, None));
    assert_eq!(row.section, Section::Review);
}

/// After a restart nobody is out of reach for not being told of yet.
#[test]
fn a_restart_changes_no_row() {
    let mut desk = Desk::of(&AGENTS, &[]);
    desk.working(API, "Go on");
    let (waits, _) = desk.send(OWNER, &[API], "And then?");
    let before = (row(&desk), word(&desk, IOS));
    desk.restart(true);
    assert_eq!((row(&desk), word(&desk, IOS)), before);
    assert_eq!(word(&desk, API), Word::Working);
    assert_eq!(desk.shown(&waits, API), Shown::Queued(None));
    desk.state(API, State::Away);
    assert_eq!(word(&desk, API), Word::Away);
}

/// A step says what of the group shows anew, and nothing when nothing does.
#[test]
fn a_step_says_what_changed() {
    let mut desk = Desk::of(&AGENTS, &[]);
    let mut ids = 50_000;
    let mut step = |desk: &mut Desk, event: Event| {
        let mut now = Now {
            ms: desk.ms + 1,
            ids: &mut || {
                ids += 1;
                ids
            },
        };
        let step = desk.keeper.step(&mut now, event).unwrap();
        let changed = step.changed.clone();
        let effects = step.commit();
        desk.ms += 1;
        (changed, effects)
    };
    let send = desk.message(OWNER, &[API], "Go on", "send");
    let (changed, effects) = step(&mut desk, send);
    let sent = desk.keeper.group().entries[0].id.clone();
    assert_eq!((changed.entries, changed.group), (vec![sent.clone()], true));
    let start = one_start(&effects);
    let started = Event::Started {
        turn: start.turn,
        answer: taken(),
    };
    let (changed, _) = step(&mut desk, started.clone());
    assert_eq!((changed.entries, changed.group), (vec![sent], true));
    let nothing = Changed::default();
    assert_eq!(step(&mut desk, started).0, nothing);
    // Only when it matters here: what it does in its own chat does not.
    let own = Event::State {
        no: IOS,
        state: State::not(Why::Working),
    };
    assert_eq!(step(&mut desk, own).0, nothing);
    let limit = Event::State {
        no: IOS,
        state: State::not(Why::Limit),
    };
    let (changed, _) = step(&mut desk, limit);
    assert!(changed.entries.is_empty() && changed.group);
    assert_eq!(step(&mut desk, Event::More { no: IOS }).0, nothing);
    let title = step(&mut desk, Event::Title("Release 9".into())).0;
    assert!(title.entries.is_empty() && title.group);
}
