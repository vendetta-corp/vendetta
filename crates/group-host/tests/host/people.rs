//! What a person in the group is told, asks, and is refused.

use crate::world::{ID, Life, key};
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_group_host::{Error, Message, PersonIs};
use vendetta_message_log::NewFile;
use vendetta_protocol::rpc::{group_chats::AskIs, group_people::*};

const SINCE: i64 = 5_000;

/// Api and Web, a message of before, and Ana who reads from now on.
fn with_ana() -> (Life, PersonIs) {
    let life = Life::group_of(&["Api", "Web"]);
    let picture = Message {
        files: vec![file("image/png", b"early")],
        ..life.message("early", "@Api the SECRET of before")
    };
    life.ask(|groups| groups.send(ID, picture)).unwrap();
    life.asked("Api", 1);
    life.replies("Api", "The SECRET is known.");
    life.until_group(|group| !group.members[0].busy);
    add(&life, "ana", false);
    let ana = life.person("", "ana", SINCE);
    (life, ana)
}

fn add(life: &Life, name: &str, all: bool) {
    let mut world = life.shared.0.lock().unwrap();
    world.people.insert(name.into(), SINCE);
    drop(world);
    life.ask(|groups| groups.add_person(ID, ("", name), None, all))
        .unwrap();
}

fn file(media_type: &str, bytes: &[u8]) -> NewFile {
    NewFile {
        bytes: bytes.to_vec(),
        media_type: media_type.into(),
    }
}

fn read(life: &Life, who: &PersonIs, asked: PersonGroupRead) -> Result<PersonRows, Error> {
    let asked = PersonGroupRead {
        group: ID.into(),
        ..asked
    };
    life.ask(|groups| groups.person_read(who, &asked))
}

fn all(life: &Life, who: &PersonIs) -> Vec<PersonRow> {
    let rows = read(life, who, PersonGroupRead::default()).unwrap();
    assert!(!rows.more);
    rows.rows
}

fn own(life: &Life, who: &PersonIs) -> PersonGroup {
    let list = life.ask(|groups| groups.person_groups(who)).unwrap();
    assert!(!list.partial);
    list.groups.into_iter().next().expect("a group of theirs")
}

fn piece(life: &Life, who: &PersonIs, n: i64, file: usize) -> Result<PersonPiece, Error> {
    let asked = PersonGroupFile {
        group: ID.into(),
        n,
        file,
        offset: 0,
    };
    life.ask(|groups| groups.person_file(who, &asked))
}

#[test]
fn nothing_of_before_they_came_is_told_in_any_way() {
    let (life, ana) = with_ana();
    let first = own(&life, &ana).first;
    let asked = |before, after| {
        let limit = None;
        let group = String::new();
        read(
            &life,
            &ana,
            PersonGroupRead {
                group,
                before,
                after,
                limit,
            },
        )
    };
    for before in [i64::MIN, 0, 1, first] {
        assert_eq!(asked(Some(before), None), Err(Error::NoMessage), "{before}");
        assert_eq!(asked(Some(before), Some(0)), Err(Error::NoMessage));
    }
    for after in [i64::MIN, 0, first - 1] {
        let rows = asked(None, Some(after)).unwrap();
        assert_eq!((rows.first, rows.rows[0].n), (first, first), "{after}");
    }
    for n in [i64::MIN, 0, 3, first - 1, i64::MAX] {
        assert_eq!(piece(&life, &ana, n, 0), Err(Error::NoMessage), "{n}");
    }
    // Before them, by the owner's own answer to it.
    let answers = Message {
        re: Some(3),
        ..life.message("answers", "As I said")
    };
    life.ask(|groups| groups.send(ID, answers)).unwrap();
    let row = all(&life, &ana).pop().unwrap();
    assert_eq!((row.re, row.re_earlier), (None, true));
    let theirs = Message {
        re: Some(3),
        ..life.message("theirs", "What was that?")
    };
    let sent = life.ask(|groups| groups.person_send(&ana, ID, theirs));
    assert_eq!(sent, Err(Error::NoMessage));
    let told = serde_json::to_string(&(all(&life, &ana), own(&life, &ana))).unwrap();
    assert!(!told.contains("SECRET"), "{told}");

    add(&life, "eve", true);
    let eve = life.person("", "eve", SINCE);
    let rows = all(&life, &eve);
    assert_eq!(rows[0].n, 1);
    let early = rows.iter().find(|row| !row.files.is_empty()).unwrap();
    let picture = piece(&life, &eve, early.n, 0).unwrap();
    assert_eq!(picture.data, STANDARD.encode(b"early"));
}

/// Each field that goes out is named here: one more is a decision.
#[test]
fn a_person_is_told_these_fields_and_no_other() {
    let (life, ana) = with_ana();
    let sent = Message {
        files: vec![file("image/png", b"p"), file("application/pdf", b"%PDF")],
        ..life.message("hers", "@Api look")
    };
    let n = life
        .ask(|groups| groups.person_send(&ana, ID, sent))
        .unwrap();
    life.asked("Api", 2);
    life.until_group(|group| group.asks.iter().any(|ask| ask.state == AskIs::Given));
    let own = serde_json::to_value(own(&life, &ana)).unwrap();
    assert_eq!(
        own,
        serde_json::json!({
            "id": ID, "title": "Release", "you": 3, "first": n - 1, "last": n,
            "members": [
                {"no": 1, "name": "Api", "state": "works"},
                {"no": 2, "name": "Web", "state": "rests"},
            ],
            "people": [{"no": 3, "name": "Ana"}],
            "asks": [{"row": n, "member": 1, "state": "given"}],
        })
    );
    let mut rows = serde_json::to_value(all(&life, &ana)).unwrap();
    for row in rows.as_array_mut().unwrap() {
        assert!(row["at_ms"].take().is_i64());
    }
    assert_eq!(
        rows,
        serde_json::json!([
            {"n": n - 1, "at_ms": null, "kind": "joined", "from": 3, "name": "Ana"},
            {"n": n, "at_ms": null, "kind": "message", "from": 3, "name": "Ana",
             "text": "@Api look", "client_id": "hers", "files": [
                {"media_type": "image/png", "size": 1, "picture": true},
                {"media_type": "application/pdf", "size": 4},
            ]},
        ])
    );
    // Another's name of a message is not told.
    add(&life, "eve", true);
    let eve = life.person("", "eve", SINCE);
    let mut hers = all(&life, &eve).into_iter();
    assert!(hers.any(|row| row.n == n && row.client_id.is_none()));
    assert_eq!(piece(&life, &ana, n, 0).unwrap().size, 1);
    // Another file, and one that is not there.
    for file in [1, 2, usize::MAX] {
        assert_eq!(piece(&life, &ana, n, file), Err(Error::NoMessage));
    }
}

#[test]
fn what_is_for_the_owner_alone_leaves_only_its_number() {
    let (life, ana) = with_ana();
    life.ask(|groups| groups.rename(ID, Some(1), "Server"))
        .unwrap();
    life.ask(|groups| groups.remove(ID, 2)).unwrap();
    let rows = read(&life, &ana, PersonGroupRead::default()).unwrap();
    let kinds: Vec<_> = rows.rows.iter().map(|row| (row.kind, &*row.name)).collect();
    assert_eq!(
        kinds,
        [(PersonRowKind::Joined, "Ana"), (PersonRowKind::Left, "Web")]
    );
    assert_eq!(rows.last - rows.first, 2, "one is missing in between");
    let members = own(&life, &ana).members;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].name, "Server");
}

#[test]
fn pages_go_both_ways_and_miss_nothing() {
    let (life, ana) = with_ana();
    for at in 0..7 {
        life.try_send(&format!("m{at}"), &format!("m{at}")).unwrap();
    }
    let every = all(&life, &ana);
    let limit = Some(3);
    let (mut back, mut before) = (Vec::new(), None);
    loop {
        let asked = PersonGroupRead {
            before,
            limit,
            ..PersonGroupRead::default()
        };
        let page = read(&life, &ana, asked).unwrap();
        before = Some(page.first);
        back.splice(0..0, page.rows);
        if !page.more {
            break;
        }
    }
    assert_eq!(back, every);
    let (mut on, mut after) = (Vec::new(), Some(0));
    loop {
        let asked = PersonGroupRead {
            after,
            limit,
            ..PersonGroupRead::default()
        };
        let page = read(&life, &ana, asked).unwrap();
        after = Some(page.last);
        on.extend(page.rows);
        if !page.more {
            break;
        }
    }
    assert_eq!(on, every);
    // Behind the last there is nothing yet, and it is asked for again from there.
    let asked = PersonGroupRead {
        after,
        ..PersonGroupRead::default()
    };
    let page = read(&life, &ana, asked).unwrap();
    assert!(page.rows.is_empty() && !page.more);
    assert_eq!(Some(page.last), after);
}

/// Replies are long: a page has as much as a phone takes, and says where it ends.
#[test]
fn a_page_of_long_rows_ends_early() {
    let (life, ana) = with_ana();
    let long = "x".repeat(700_000);
    for turn in 0..3 {
        life.try_send(&format!("m{turn}"), "@Api go").unwrap();
        life.asked("Api", turn + 2);
        life.replies("Api", &long);
        life.until_group(|group| !group.members[0].busy);
    }
    let every = own(&life, &ana);
    let newest = read(&life, &ana, PersonGroupRead::default()).unwrap();
    assert!(newest.more && newest.first > every.first);
    assert_eq!(newest.last, every.last);
    assert_eq!(newest.rows[0].n, newest.first);
    let after = Some(0);
    let first = read(
        &life,
        &ana,
        PersonGroupRead {
            after,
            ..PersonGroupRead::default()
        },
    );
    let first = first.unwrap();
    assert!(first.more && first.last < every.last);
    assert_eq!(first.rows.last().unwrap().n, first.last);
}

#[test]
fn who_is_in_no_group_is_told_of_none() {
    let (life, ana) = with_ana();
    let made_again = life.person("", "ana", SINCE + 1_000);
    let elsewhere = life.person("another", "ana", SINCE);
    let nobody = life.person("", "eve", SINCE);
    for who in [made_again, elsewhere, nobody] {
        let list = life.ask(|groups| groups.person_groups(&who)).unwrap();
        assert_eq!(list, PersonGroupList::default());
        let unknown = PersonGroupRead {
            group: "00000000000000ff".into(),
            ..PersonGroupRead::default()
        };
        let none = life.ask(|groups| groups.person_read(&who, &unknown));
        assert_eq!(none, Err(Error::None));
        assert_eq!(read(&life, &who, PersonGroupRead::default()), none);
        assert_eq!(piece(&life, &who, 1, 0), Err(Error::None));
        let sent = life.message("x", "@Api go");
        let sent = life.ask(|groups| groups.person_send(&who, ID, sent));
        assert_eq!(sent, Err(Error::None));
        let stop = PersonGroupStop {
            group: ID.into(),
            ..PersonGroupStop::default()
        };
        let stopped = life.ask(|groups| groups.person_stop(&who, &stop));
        assert_eq!(stopped, Err(Error::None));
        let again = life.ask(|groups| groups.person_asks_again(&who, ID, 3, 1));
        assert_eq!(again, Err(Error::None));
    }
    // They left, and leaving again is no error.
    for _ in 0..2 {
        life.ask(|groups| groups.person_leaves(&ana, ID)).unwrap();
        let read = read(&life, &ana, PersonGroupRead::default());
        assert_eq!(read, Err(Error::None));
    }
}

#[test]
fn a_member_that_asks_its_owner_only_waits_for_them() {
    let (life, ana) = with_ana();
    let sent = life.message("hers", "@Api go");
    life.ask(|groups| groups.person_send(&ana, ID, sent))
        .unwrap();
    life.asked("Api", 2);
    life.with_turn("Api", |turn| turn.waits_for = Some("approval"));
    life.listed("Api", "approval");
    life.until_group(|group| group.members[0].waits_for.is_some());
    assert_eq!(
        own(&life, &ana).members[0].state,
        PersonMemberIs::WaitsForOwner
    );
    let stop = PersonGroupStop {
        group: ID.into(),
        no: Some(1),
        row: None,
    };
    life.ask(|groups| groups.person_stop(&ana, &stop)).unwrap();
    life.until_group(|group| !group.members[0].busy);
    let asks = own(&life, &ana).asks;
    assert_eq!(asks[0].why, Some(PersonAskEnd::Stopped));
    assert!(asks[0].again);
}

#[test]
fn a_group_whose_file_cant_be_read_is_no_group_they_left() {
    let (mut life, ana) = with_ana();
    life.dies();
    std::fs::write(life.file(), "{").unwrap();
    life.lives();
    let list = life.ask(|groups| groups.person_groups(&ana)).unwrap();
    assert!(list.partial && list.groups.is_empty());
    let read = read(&life, &ana, PersonGroupRead::default());
    assert_eq!(read, Err(Error::Failed));
}

#[test]
fn one_removed_from_the_host_goes_from_every_group_and_one_added_meanwhile_stays() {
    let (life, ana) = with_ana();
    let people = |people: &[(&str, i64)], as_of_ms| {
        let people = people.iter().map(|(name, created_ms)| WorkersPerson {
            name: (*name).into(),
            created_ms: *created_ms,
        });
        let people: Vec<_> = people.collect();
        assert!(life.ask(|groups| groups.people_are("", &people, as_of_ms)));
        life.group().people[0].left
    };
    assert!(!people(&[("ana", SINCE)], 90_000));
    assert!(!people(&[], SINCE + 900), "looked before she was made");
    life.ask(|groups| groups.people_are("another", &[], 90_000));
    assert!(!life.group().people[0].left);
    assert!(people(&[("ana", SINCE + 1_000)], 90_000));
    let read = read(&life, &ana, PersonGroupRead::default());
    assert_eq!(read, Err(Error::None));
}

#[test]
fn a_removal_that_was_not_done_is_said_and_done_when_told_again() {
    let (life, _) = with_ana();
    let waits = life.message("hers", "@Api go");
    let ana = life.person("", "ana", SINCE);
    life.ask(|groups| groups.person_send(&ana, ID, waits))
        .unwrap();
    // The log isn't open yet.
    let log = life.shared.0.lock().unwrap().log.take();
    life.groups.log_opened();
    let told = || life.ask(|groups| groups.people_are("", &[], 90_000));
    assert!(!told());
    assert!(!life.group().people[0].left);
    life.shared.0.lock().unwrap().log = log;
    life.groups.log_opened();
    assert!(told());
    assert!(life.group().people[0].left);
}

#[test]
fn the_owner_is_told_who_stopped_what_they_had_asked() {
    let (life, ana) = with_ana();
    let stop = |no| {
        let group = ID.into();
        let row = None;
        let stop = PersonGroupStop { group, no, row };
        life.ask(|groups| groups.person_stop(&ana, &stop)).unwrap();
    };
    let told = || {
        let mut alerts = life.alerts();
        alerts.retain(|alert| alert.contains("stopped"));
        alerts
    };
    // Her own is hers alone.
    let hers = life.message("hers", "@Api go");
    life.ask(|groups| groups.person_send(&ana, ID, hers))
        .unwrap();
    life.asked("Api", 2);
    stop(Some(1));
    life.until_group(|group| !group.members[0].busy);
    assert!(told().is_empty());
    life.try_send("mine", "@Web the SECRET").unwrap();
    life.asked("Web", 1);
    stop(Some(1));
    assert!(told().is_empty());
    stop(Some(2));
    assert_eq!(told(), ["Ana stopped Web."]);
    life.until_group(|group| !group.members[1].busy);
    life.try_send("again", "@Web go").unwrap();
    life.asked("Web", 2);
    stop(None);
    assert_eq!(told(), ["Ana stopped Web.", "Ana stopped the group."]);
    // The group says it too, to its owner alone.
    let notices: Vec<_> = life.rows().into_iter().filter_map(|row| row.data).collect();
    assert_eq!(
        notices
            .iter()
            .filter(|data| data.contains("\"by\":\"Ana\""))
            .count(),
        3
    );
    assert!(
        all(&life, &ana)
            .iter()
            .all(|row| !row.text.contains("stopped"))
    );
}

#[test]
fn a_reply_to_their_own_ask_is_to_them() {
    let (life, ana) = with_ana();
    let hers = life.message("hers", "@Api go");
    life.ask(|groups| groups.person_send(&ana, ID, hers))
        .unwrap();
    life.asked("Api", 2);
    life.replies("Api", "Done.");
    life.until_group(|group| !group.members[0].busy);
    let last = all(&life, &ana).pop().unwrap();
    assert!(last.kind == PersonRowKind::Reply && last.to_you);
}

#[test]
fn only_a_person_of_the_owners_own_computer_is_added() {
    let life = Life::group_of(&["Api"]);
    let add = |line: &str, name: &str| {
        life.ask(|groups| groups.add_person(ID, (line, name), None, false))
    };
    assert_eq!(add("", "ana").unwrap_err(), Error::NoPerson);
    life.shared
        .0
        .lock()
        .unwrap()
        .people
        .insert("ana".into(), SINCE);
    assert_eq!(add("made-1", "ana").unwrap_err(), Error::NoPerson);
    let group = add("", "ana").unwrap();
    assert_eq!((&*group.people[0].name, group.people[0].no), ("Ana", 2));
    assert_eq!(add("", "ana").unwrap_err(), Error::AlreadyIn);
    for (said, why) in [
        ("Unknown method group_person", Error::Older("eve".into())),
        ("no link", Error::Unreachable("eve".into())),
    ] {
        life.shared.0.lock().unwrap().refuse = Some(("group_person", said));
        assert_eq!(add("", "eve").unwrap_err(), why);
    }
    let named = life.ask(|groups| groups.rename(ID, Some(2), "Api"));
    assert_eq!(named.unwrap().people[0].name, "Api 2");
    let group = life.ask(|groups| groups.remove(ID, 2)).unwrap();
    assert!(group.people[0].left);
}

#[test]
fn the_owner_is_told_of_what_waits_for_them_and_of_what_is_written_to_them() {
    let (life, ana) = with_ana();
    let before = life.alerts().len();
    let sends = |id: &str, text: &str| {
        let sent = life.message(id, text);
        life.ask(|groups| groups.person_send(&ana, ID, sent))
            .unwrap()
    };
    sends("one", "Just talking.");
    sends("two", "@The owner, please look.");
    sends("two", "@The owner, please look.");
    assert_eq!(life.alerts()[before..], ["Ana wrote to you."]);
    // The prompt is the person's, and says so.
    sends("three", "@Web go");
    let prompt = life.asked("Web", 1);
    assert!(prompt.contains("The person \"Ana\" asks you; the owner has not."));
    let calls = &life.shared.0.lock().unwrap().calls;
    let turn = calls
        .iter()
        .rev()
        .find(|(of, call)| *of == "group_turn" && call["agent"] == key("Web"));
    let turn = &turn.unwrap().1;
    assert!(turn["starts"] == true && turn["unless_paused"] == true);
}

#[test]
fn a_person_writes_ten_messages_a_minute_by_the_logs_own_clock() {
    let (life, ana) = with_ana();
    for at in 0..10 {
        let sent = life.message(&format!("s{at}"), "@Api @Web go");
        life.ask(|groups| groups.person_send(&ana, ID, sent))
            .unwrap();
        for (name, before) in [("Api", 1), ("Web", 0)] {
            life.asked(name, at + 1 + before);
            life.replies(name, "Done.");
        }
        life.until_group(|group| group.members.iter().all(|member| !member.busy));
    }
    let sent = life.message("more", "@Api more");
    let refused = life.ask(|groups| groups.person_send(&ana, ID, sent));
    assert_eq!(refused, Err(Error::TooFast), "ten in this minute");
}

/// Nothing else changes with a message that asks nobody: their apps read on by this alone.
#[test]
fn news_comes_with_each_row_once_people_read_it() {
    let life = Life::group_of(&["Api"]);
    let changes = || life.shared.0.lock().unwrap().changes;
    let before = changes();
    life.send("To nobody");
    assert_eq!(changes(), before);
    add(&life, "ana", false);
    let before = changes();
    life.send("Still to nobody");
    assert_eq!(changes(), before + 1);
}
