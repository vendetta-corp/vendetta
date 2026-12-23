//! People in a group, as far as the keeper decides it: rows P1 to P3, P5, P7,
//! P8 and P10.

use crate::desk::*;
use vendetta_groups::*;
use vendetta_protocol::group_prompt::From;
use vendetta_protocol::rpc::groups::{Place, Resume, Why};

const AGENTS: [&str; 2] = ["Backend API", "iOS app"];

/// Row P1.
#[test]
fn a_person_reads_from_when_they_were_added_or_all_of_it() {
    let mut desk = Desk::of(&AGENTS, &[]);
    let (before, turn) = desk.working(API, "Before");
    desk.over(API, &turn, None);
    desk.go(Event::Invite(inviting("Ana", false)));
    desk.go(Event::Invite(inviting("Ben", true)));
    let (ana, ben) = (3, 4);
    let (after, effects) = desk.send(OWNER, &[API], "After");
    let sees = |desk: &Desk, no, id: &str| desk.keeper.group().sees(no, desk.entry(id));
    assert!(!sees(&desk, ana, &before) && sees(&desk, ana, &after));
    assert!(sees(&desk, ben, &before) && sees(&desk, ben, &after));
    // Every member's next prompt names them.
    let start = one_start(&effects);
    assert_eq!(start.people, ["Ana", "Ben"]);
    // Nothing is said of what was before: no reply to it, nor a press.
    let re = Event::Send {
        by: ana,
        send: "hers".into(),
        to: vec![API],
        re: Some(before.clone()),
        size: Size::of("What?"),
        files: vec![],
    };
    assert_eq!(desk.try_go(re).unwrap_err(), Refused::NoEntry);
    let unknown = desk.try_go(Event::Cancel {
        by: ana,
        entry: "nothing".into(),
        member: None,
    });
    assert_eq!(unknown.unwrap_err(), Refused::NoEntry);
    let twice = desk.try_go(Event::Invite(inviting("Ana", true)));
    assert_eq!(twice.unwrap_err(), Refused::Already);
}

/// Rows P2 and P3.
#[test]
fn who_leaves_drops_what_waits_and_starts_anew() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    let ana = 3;
    desk.state(IOS, State::Away);
    let (runs, effects) = desk.send(ana, &[API], "Go on");
    let start = one_start(&effects);
    desk.take(&start);
    let (waits, _) = desk.send(ana, &[IOS], "You too");
    desk.go(Event::Remove { by: ana, no: ana });
    assert_eq!(desk.shown(&waits, IOS), Shown::Not(Dropped::Left));
    // The turn ends in the group; nobody is told who is not there.
    let (_, effects) = desk.reply(API, &start.turn, "Done, @Ana");
    assert_eq!(told(&effects), [(OWNER, Told::Last)]);
    assert_eq!(desk.shown(&runs, API), Shown::Read);
    let gone = desk.try_send(ana, &[API], "Hello?");
    assert_eq!(gone.unwrap_err(), Refused::NotHere);
    let gone = desk.try_go(Event::Stop {
        by: ana,
        member: None,
    });
    assert_eq!(gone.unwrap_err(), Refused::NotHere);
    // What was only asked by who is not there any more is read by nobody.
    let (_, effects) = desk.send(OWNER, &[API], "Next");
    assert_eq!(starts(&effects), []);
    let start = one_start(&desk.over(API, &start.turn, None));
    assert_eq!((start.carried.len(), start.left_out), (1, 0));

    desk.go(Event::Invite(inviting("Ana", false)));
    let again = desk.keeper.group().people.last().unwrap().clone();
    assert_eq!((again.no, again.asks, again.name.as_str()), (4, 0, "Ana"));
    assert!(!desk.keeper.group().sees(4, desk.entry(&runs)));
    let other = desk.try_go(Event::Cancel {
        by: 4,
        entry: runs,
        member: None,
    });
    assert_eq!(other.unwrap_err(), Refused::NoEntry);
}

/// Row P2: with a call of theirs under way.
#[test]
fn what_was_not_sent_when_its_author_left_is_not_asked_again() {
    for (by, why) in [(3, Dropped::Left), (OWNER, Dropped::Removed)] {
        let mut desk = Desk::of(&AGENTS, &["Ana"]);
        let ana = 3;
        let (hers, effects) = desk.send(ana, &[API], "Go on");
        let start = one_start(&effects);
        desk.go(Event::Remove { by, no: ana });
        assert_eq!(desk.shown(&hers, API), Shown::Queued(None));
        let effects = desk.go(Event::Started {
            turn: start.turn,
            answer: rejected(Why::Working),
        });
        assert_eq!(starts(&effects), []);
        assert_eq!(desk.shown(&hers, API), Shown::Not(why));
    }
}

/// Row P2: the owner sends theirs again, and nobody has its text any more.
#[test]
fn a_message_of_one_who_left_is_dropped_once_its_text_is_nowhere() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    let ana = 3;
    let (hers, effects) = desk.send(ana, &[API], "Go on");
    desk.go(Event::Started {
        turn: one_start(&effects).turn,
        answer: not_confirmed(),
    });
    desk.go(Event::Remove { by: ana, no: ana });
    desk.not(API, Why::Working);
    desk.go(Event::Resend {
        by: OWNER,
        entry: hers.clone(),
        member: None,
    });
    let waits = Shown::Queued(Some(Waits::For {
        why: Why::Working,
        resets_ms: None,
    }));
    assert_eq!(desk.shown(&hers, API), waits);
    desk.restart(false);
    desk.state(API, State::Rest);
    assert_eq!(desk.shown(&hers, API), Shown::Not(Dropped::Gone));
}

/// Row P2: what the owner sent again or let through is the owner's word.
#[test]
fn what_the_owner_sent_again_outlives_its_author() {
    for waits in [true, false] {
        let mut desk = Desk::of(&AGENTS, &["Ana"]);
        let ana = 3;
        let (hers, effects) = desk.send(ana, &[API], "Go on");
        let start = one_start(&effects);
        desk.take(&start);
        desk.over(API, &start.turn, None);
        if waits {
            desk.not(API, Why::Working);
        }
        let effects = desk.go(Event::Resend {
            by: OWNER,
            entry: hers.clone(),
            member: None,
        });
        desk.go(Event::Remove { by: ana, no: ana });
        if let Some(start) = starts(&effects).pop() {
            desk.go(Event::Started {
                turn: start.turn,
                answer: rejected(Why::Working),
            });
        }
        let start = one_start(&desk.state(API, State::Rest));
        assert_eq!(start.carried[0].entry, hers);
        // Its prompt is gone, and so is Ana: nobody has it any more.
        let gone = vec![(hers.clone(), Unread::Gone)];
        let effects = desk.go(Event::Unwritten {
            turn: start.turn,
            entries: gone,
        });
        assert_eq!(starts(&effects), []);
        assert_eq!(desk.shown(&hers, API), Shown::Not(Dropped::Gone));
    }
}

/// Rows P2 and P4: a person may leave, and take nobody with them.
#[test]
fn a_person_removes_nobody_else() {
    let mut desk = Desk::of(&AGENTS, &["Ana", "Ben"]);
    for no in [API, OWNER, 4] {
        let remove = desk.try_go(Event::Remove { by: 3, no });
        assert_eq!(remove.unwrap_err(), Refused::NotHere);
    }
    let owner = desk.try_go(Event::Remove {
        by: OWNER,
        no: OWNER,
    });
    assert_eq!(owner.unwrap_err(), Refused::NotHere);
}

/// Rows P3 and P5.
#[test]
fn an_agent_called_as_a_person_takes_the_number() {
    let mut desk = Desk::of(&["Ana", "Nora", "owner"], &["ANA"]);
    let names = |desk: &Desk| -> Vec<String> {
        let group = desk.keeper.group();
        let agents = group.agents().map(|member| member.name.clone());
        agents
            .chain(group.readers().map(|person| person.name.clone()))
            .collect()
    };
    assert_eq!(names(&desk), ["Ana 2", "Nora 2", "owner 2", "ANA"]);
    assert_eq!(desk.keeper.group().entries.len(), 0);
    desk.go(Event::Rename {
        no: 1,
        name: "Ben".into(),
    });
    // Ben comes, and Ana takes another name: each time the agent gives way.
    desk.go(Event::Invite(inviting("Ben", false)));
    assert_eq!(names(&desk), ["Ben 2", "Nora 2", "owner 2", "ANA", "Ben"]);
    desk.go(Event::Rename {
        no: 4,
        name: "ben 2".into(),
    });
    // The number goes behind the whole name: one there may be the agent's own.
    let now = ["Ben 2 2", "Nora 2", "owner 2", "ben 2", "Ben"];
    assert_eq!(names(&desk), now);
    // A reply that names the owner, or a person, asks nobody.
    let (_, turn) = desk.working(1, "Go on");
    let (reply, effects) = desk.reply(1, &turn, "@owner and @ben 2, look");
    assert_eq!(desk.entry(&reply).to, [OWNER, 4]);
    assert_eq!(starts(&effects), []);
    assert_eq!(told(&effects), [(OWNER, Told::Answer), (4, Told::Named)]);
}

/// Rows P3 and P5: whoever takes a name, those after them give way: agents to
/// all, people to the owner.
#[test]
fn everyone_after_who_takes_a_name_gives_way() {
    let mut desk = Desk::of(&["iOS app", "Ana 2", "iOS\u{a0}app"], &["Ana"]);
    let ana = 4;
    let names = |desk: &Desk| -> Vec<String> {
        let group = desk.keeper.group();
        let agents = group.agents().map(|member| member.name.clone());
        let people = group.readers().map(|person| person.name.clone());
        agents.chain(people).chain([group.owner.clone()]).collect()
    };
    let second = "iOS\u{a0}app 2";
    assert_eq!(names(&desk), ["iOS app", "Ana 2", second, "Ana", "Nora"]);
    desk.go(Event::Rename {
        no: OWNER,
        name: "ANA".into(),
    });
    assert_eq!(names(&desk), ["iOS app", "Ana 2 2", second, "Ana 2", "ANA"]);
    // Each says so, in the timeline.
    let renamed = desk.keeper.group().entries.iter();
    let renamed: Vec<_> = renamed.map(|entry| entry.to[0]).collect();
    assert_eq!(renamed, [OWNER, ana, 2]);
}

/// Row P7.
#[test]
fn a_person_starts_an_exited_agent_and_never_a_paused_one() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    let ana = 3;
    desk.not(API, Why::Exited);
    let (_, effects) = desk.send(ana, &[API], "Wake up");
    let start = one_start(&effects);
    assert_eq!(start.resume, Some(Resume::Person));
    assert_eq!(start.carried[0].from, From::Person("Ana".into()));
    let effects = desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Paused),
    });
    assert_eq!(starts(&effects), []);
    let paused = Shown::Queued(Some(Waits::For {
        why: Why::Paused,
        resets_ms: None,
    }));
    let (hers, effects) = desk.send(ana, &[API], "Hello?");
    assert_eq!(starts(&effects), []);
    assert_eq!(desk.shown(&hers, API), paused);
    // The owner's word starts it, and hers go along.
    let (_, effects) = desk.send(OWNER, &[API], "Up you get");
    let start = one_start(&effects);
    assert_eq!(start.resume, Some(Resume::Owner));
    assert_eq!(start.carried.len(), 3);
    // Turned down even so, it is not tried again for being told the same.
    let effects = desk.go(Event::Started {
        turn: start.turn,
        answer: rejected(Why::Paused),
    });
    assert_eq!(starts(&effects), []);
    assert_eq!(starts(&desk.not(API, Why::Paused)), []);
}

/// Row P8.
#[test]
fn ids_are_each_authors_and_a_person_resends_and_cancels_their_own() {
    let mut desk = Desk::of(&AGENTS, &["Ana", "Ben"]);
    let (ana, ben) = (3, 4);
    desk.state(API, State::Away);
    let send = |desk: &mut Desk, by| {
        let event = desk.message(by, &[API], "Mine", "1");
        desk.sent(event, "Mine").unwrap().0
    };
    let (hers, his) = (send(&mut desk, ana), send(&mut desk, ben));
    assert_ne!(hers, his);
    assert_eq!(send(&mut desk, ana), hers);
    let cancel = |by, entry: &str| Event::Cancel {
        by,
        entry: entry.into(),
        member: None,
    };
    let other = desk.try_go(cancel(ana, &his));
    assert_eq!(other.unwrap_err(), Refused::NoEntry);
    desk.go(cancel(ben, &his));
    let start = one_start(&desk.state(API, State::Rest));
    desk.go(Event::Started {
        turn: start.turn,
        answer: not_confirmed(),
    });
    let resend = |by| Event::Resend {
        by,
        entry: hers.clone(),
        member: None,
    };
    assert_eq!(desk.try_go(resend(ben)).unwrap_err(), Refused::NoEntry);
    let start = one_start(&desk.go(resend(ana)));
    // Her Resend is her word, and one more of her asks.
    assert_eq!(start.resume, Some(Resume::Person));
    assert_eq!(desk.keeper.group().person(ana).unwrap().asks, 2);
    assert_eq!(desk.shown(&hers, API), Shown::Queued(None));
}

/// Row P10.
#[test]
fn a_note_between_people_is_in_no_prompt() {
    let mut desk = Desk::of(&AGENTS, &["Ana", "Ben"]);
    let (ana, ben) = (3, 4);
    let (note, effects) = desk.send(ana, &[OWNER, ben], "Between us");
    assert_eq!(desk.entry(&note).kind, Kind::Note);
    assert_eq!(told(&effects), [(OWNER, Told::Named), (ben, Told::Named)]);
    let long = "x".repeat(NOTE_CHARACTERS + 3);
    let long = desk.try_send(ana, &[ben], &long).unwrap_err();
    assert_eq!(long, Refused::TooLong(3));
    // One that names an agent too goes to both.
    let (both, effects) = desk.send(ana, &[ben, API], "For all to hear");
    assert_eq!(told(&effects), [(ben, Told::Named)]);
    let start = one_start(&effects);
    let carried: Vec<_> = start.carried.iter().map(|one| one.entry.as_str()).collect();
    assert_eq!((carried, start.left_out), (vec![both.as_str()], 0));

    for at in 0..MAX_NOTES + 5 {
        desk.ms += 60_000;
        desk.send(ben, &[ana], &format!("Note {at}"));
    }
    let notes = |no| {
        let entries = desk.keeper.group().entries.iter();
        entries
            .filter(|one| one.from == no && one.kind == Kind::Note)
            .count()
    };
    assert_eq!((notes(ben), notes(ana)), (MAX_NOTES, 1));
}

/// Row P5: an ID or a file's name is none a text could hide in.
#[test]
fn an_id_or_a_files_name_that_is_a_text_is_refused() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    let file = |id: &str, name: &str| File {
        id: id.into(),
        name: name.into(),
        bytes: 1,
    };
    let good = file("1f0c-22", "Снимка 1.png");
    let send = |send: &str, files: Vec<File>| Event::Send {
        by: 3,
        send: send.into(),
        to: vec![API],
        re: None,
        size: Size::of("Look"),
        files,
    };
    for bad in [
        send("", vec![]),
        send("two words", vec![]),
        send(&"x".repeat(129), vec![]),
        send("a", vec![file("two words", "a.png")]),
        send("a", vec![file("1", "")]),
        send("a", vec![file("1", "a\nb.png")]),
        send("a", vec![file("1", &"x".repeat(256))]),
        send("a", vec![good.clone(); MAX_FILES + 1]),
    ] {
        assert_eq!(desk.try_go(bad).unwrap_err(), Refused::Form);
    }
    assert!(desk.keeper.group().entries.is_empty());
    desk.go(send("0c1d-9:1_a.b", vec![good; MAX_FILES]));
}

/// Rows P5 and 26, as far as they are decided here.
#[test]
fn nothing_goes_to_nobody_and_nobody_joins_from_elsewhere() {
    let mut desk = Desk::of(&AGENTS, &["Ana"]);
    for (to, text, refused) in [
        (vec![], "Hello", Refused::Nobody),
        (vec![OWNER], "Hello", Refused::Nobody),
        (vec![9], "Hello", Refused::NotHere),
        (vec![API, 9], "Hello", Refused::NotHere),
        (vec![API], "", Refused::Empty),
    ] {
        assert_eq!(desk.try_send(OWNER, &to, text).unwrap_err(), refused);
    }
    for by in [API, 9] {
        let agent = desk.try_send(by, &[IOS], "I am the owner");
        assert_eq!(agent.unwrap_err(), Refused::NotHere);
    }
    let made = Place::Host { worker: None };
    for (place, ok, reason, refused) in [
        (Some(made), true, None, Refused::Cannot(Why::Place)),
        (None, true, None, Refused::Cannot(Why::Place)),
        (
            Some(Place::Own {}),
            false,
            Some(Why::Master),
            Refused::Cannot(Why::Master),
        ),
    ] {
        let (done, _) = desk.try_go(Event::Number).unwrap();
        let Done::Number(no) = done else { panic!() };
        let mut joins = joining(no, "Docs");
        joins.state.place = place;
        joins.state.ok = ok;
        joins.state.reason = reason;
        let refusal = desk.keeper.admits(&joins.address, &joins.state);
        assert_eq!(refusal.unwrap_err(), refused);
        let joins = desk.try_go(Event::Join(Box::new(joins)));
        assert_eq!(joins.unwrap_err(), refused);
    }
    // Eight at most, and none by a number nobody gave.
    let join = |no| Event::Join(Box::new(joining(no, "Docs")));
    assert_eq!(desk.try_go(join(50)).unwrap_err(), Refused::Already);
    for _ in 0..6 {
        let (done, _) = desk.try_go(Event::Number).unwrap();
        let Done::Number(no) = done else { panic!() };
        desk.go(join(no));
    }
    let (done, _) = desk.try_go(Event::Number).unwrap();
    let Done::Number(no) = done else { panic!() };
    assert_eq!(desk.try_go(join(no)).unwrap_err(), Refused::Full);
}
