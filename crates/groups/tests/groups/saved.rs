//! The saved form: read back as it was, and refused when it is not a group's.

use crate::desk::*;
use serde_json::{Value, json};
use vendetta_groups::*;

/// A group in which something of each kind happened.
fn busy() -> Desk {
    let mut desk = Desk::of(&["Backend API", "iOS app"], &["Ana"]);
    let ana = 3;
    let (_, turn) = desk.working(API, "Start with the server");
    desk.reply(API, &turn, "Done. @iOS app, your side? @Ana");
    desk.over(API, &turn, None);
    desk.send(ana, &[OWNER], "Between us");
    desk.send(ana, &[API, IOS], "Both of you");
    desk.go(Event::Rename {
        no: API,
        name: "Server".into(),
    });
    desk.go(Event::Stop {
        by: OWNER,
        member: Some(API),
    });
    desk
}

fn value(desk: &Desk) -> Value {
    serde_json::from_slice(&desk.disk).unwrap()
}

fn open(value: &Value) -> Result<Keeper, Unreadable> {
    Keeper::open(value.to_string().as_bytes(), [])
}

#[test]
fn it_is_read_back_as_it_was() {
    let desk = busy();
    let again = open(&value(&desk)).unwrap();
    assert_eq!(again.group(), desk.keeper.group());
    assert_eq!(again.save(), desk.disk);
    assert!(desk.keeper.group().entries.len() > 5);
}

/// No text, title apart: what was said is nowhere in it.
#[test]
fn it_holds_nothing_that_was_said() {
    let saved = String::from_utf8(busy().disk).unwrap();
    for said in ["Start with", "Done", "your side", "Between us", "Both of"] {
        assert!(!saved.contains(said), "{said}");
    }
}

#[test]
fn a_newer_form_is_left_for_who_wrote_it() {
    let mut newer = value(&busy());
    newer["version"] = json!(2);
    newer["group"] = json!({ "something": "else" });
    assert_eq!(open(&newer).unwrap_err(), Unreadable::Newer(2));
    newer["version"] = json!(0);
    assert!(matches!(open(&newer), Err(Unreadable::Damaged(_))));
}

/// What the references into one transcript say alike is there once, and each
/// is whole again.
#[test]
fn a_transcript_is_kept_once() {
    let mut desk = Desk::of(&["Backend API"], &[]);
    let (sent, turn) = desk.working(API, "Go on");
    for text in ["One", "Two"] {
        desk.reply(API, &turn, text);
    }
    let path = reference("").path;
    let saved = String::from_utf8(desk.disk.clone()).unwrap();
    assert_eq!(saved.matches(path.to_str().unwrap()).count(), 1);
    desk.restart(false);
    let group = desk.keeper.group();
    let prompt = group.prompts(desk.entry(&sent)).next().unwrap().0;
    let replies = desk.replies();
    let records = replies.iter().filter_map(|reply| reply.record());
    for record in records.chain([prompt]) {
        assert_eq!(group.reference(record), Some(reference(&record.id)));
    }
    assert_eq!(replies.len(), 2);
}

/// Cut off anywhere, it is damaged, and what is wrong says nothing of it.
#[test]
fn a_cut_one_is_damaged() {
    let saved = busy().disk;
    for at in (0..saved.len()).step_by(37) {
        let Err(Unreadable::Damaged(what)) = Keeper::open(&saved[..at], []) else {
            panic!("read half of it: {at}")
        };
        assert!(!what.contains("Ana") && !what.contains("Release"), "{what}");
    }
}

/// Each rule, broken alone.
#[test]
fn one_that_breaks_a_rule_is_damaged() {
    let good = value(&busy());
    open(&good).unwrap();
    let first = |value: &mut Value, kind: &str| {
        let entries = value["group"]["entries"].as_array().unwrap();
        let of = |entry: &Value| entry["kind"] == kind || entry["kind"].get(kind).is_some();
        entries.iter().position(of).unwrap()
    };
    type Break<'a> = (&'a str, &'a dyn Fn(&mut Value));
    let breaks: &[Break] = &[
        ("no id", &|all| all["group"]["id"] = json!("")),
        ("an unknown field", &|all| all["group"]["new"] = json!(1)),
        ("an unknown field of an ask", &|all| {
            let at = first(all, "message");
            all["group"]["entries"][at]["asks"][0]["new"] = json!(1);
        }),
        ("a number twice", &|all| {
            all["group"]["people"][0]["no"] = json!(API);
        }),
        ("a number never given", &|all| {
            all["group"]["last_no"] = json!(2);
        }),
        ("the owner's number", &|all| {
            all["group"]["members"][0]["no"] = json!(OWNER);
        }),
        ("two of one name", &|all| {
            all["group"]["members"][0]["name"] = json!("ANA");
        }),
        ("a name of two lines", &|all| {
            all["group"]["members"][0]["name"] = json!("a\nb");
        }),
        ("too many agents' asks", &|all| {
            all["group"]["agent_asks"] = json!(7);
        }),
        ("too many of a person's", &|all| {
            all["group"]["people"][0]["asks"] = json!(21);
        }),
        ("a bad entry id", &|all| {
            all["group"]["entries"][0]["id"] = json!("x");
        }),
        ("an entry twice", &|all| {
            let id = all["group"]["entries"][0]["id"].clone();
            all["group"]["entries"][1]["id"] = id;
        }),
        ("entries out of order", &|all| {
            all["group"]["entries"][0]["at_ms"] = json!(i64::MAX);
        }),
        ("an entry of nobody", &|all| {
            all["group"]["entries"][0]["from"] = json!(9);
        }),
        ("a message of an agent's", &|all| {
            let at = first(all, "message");
            all["group"]["entries"][at]["from"] = json!(IOS);
        }),
        ("a message that asks nobody", &|all| {
            let at = first(all, "message");
            all["group"]["entries"][at]["asks"] = json!([]);
        }),
        ("a note that asks", &|all| {
            let at = first(all, "note");
            let ask = json!({ "member": 0, "state": "waiting" });
            all["group"]["entries"][at]["asks"] = json!([ask]);
        }),
        ("an ask of one not named", &|all| {
            let at = first(all, "message");
            all["group"]["entries"][at]["to"] = json!([IOS]);
        }),
        ("an ask twice", &|all| {
            let at = first(all, "reply");
            let ask = json!({ "member": IOS, "state": "waiting" });
            all["group"]["entries"][at]["asks"] = json!([ask, ask]);
        }),
        ("an ask in no turn", &|all| {
            all["group"]["turns"] = json!([]);
        }),
        ("a turn that asks nothing", &|all| {
            let mut turn = all["group"]["turns"][0].clone();
            turn["id"] = json!("0123456789abcdef");
            turn["at_ms"] = json!(i64::MAX);
            all["group"]["turns"].as_array_mut().unwrap().push(turn);
        }),
        ("two open turns of one", &|all| {
            for turn in all["group"]["turns"].as_array_mut().unwrap() {
                turn["state"] = json!("running");
                turn["member"] = json!(API);
            }
        }),
        ("a record of no transcript", &|all| {
            all["group"]["transcripts"] = json!([]);
        }),
        ("a transcript twice", &|all| {
            let one = all["group"]["transcripts"][0].clone();
            let transcripts = all["group"]["transcripts"].as_array_mut().unwrap();
            transcripts.push(one);
        }),
        ("a transcript of nothing", &|all| {
            let mut one = all["group"]["transcripts"][0].clone();
            one["no"] = json!(9);
            let transcripts = all["group"]["transcripts"].as_array_mut().unwrap();
            transcripts.push(one);
        }),
        ("a turn of nobody", &|all| {
            all["group"]["turns"][0]["member"] = json!(9);
        }),
    ];
    for (what, breaks) in breaks {
        let mut bad = good.clone();
        breaks(&mut bad);
        assert!(matches!(open(&bad), Err(Unreadable::Damaged(_))), "{what}");
    }
}
