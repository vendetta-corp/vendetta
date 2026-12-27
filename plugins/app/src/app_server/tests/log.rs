//! Chats read from the message log, against a stand-in worker or coordinator.

use super::plugin::{Reply, Worker, key};
use super::*;

const WORKER: &str = "ffeeddccbbaa9988";

fn at(rev: i64) -> Value {
    json!({"epoch": "e", "rev": rev, "seen": rev, "before": [["d", 3]]})
}

fn log(socket: &mut Client, action: &str, args: Value) -> Value {
    write(
        socket,
        json!({"type": "log", "request": action, "action": action, "args": args}),
    );
    loop {
        let answer = next(socket);
        assert_ne!(answer["type"], "closed");
        if answer["type"] == "log_result" && answer["request"] == action {
            return answer;
        }
        assert_ne!(answer["type"], "log", "it was not told of anything");
    }
}

#[test]
fn a_device_reads_a_kept_chat_and_hears_of_more_once_for_each_time_it_asks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let conversation = key("conversation", &["claude", "before-clear"]);
    let listed = conversation.clone();
    let works = Arc::new(AtomicBool::new(true));
    let working = works.clone();
    let is_off = Arc::new(AtomicBool::new(false));
    let off = is_off.clone();
    let worker = Worker::serve(path.clone(), move |method, params| {
        let row = |key: i64, kind: &str, more: Value| {
            let mut row = json!({"chat": "c", "key": key, "n": key, "rev": key, "kind": kind,
                "at_ms": key, "text": format!("words {key}")});
            row.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            row
        };
        Reply::Ok(match method {
            "chat_log" => json!({"computers": [
                {"worker": WORKER, "at": at(7)}, {"worker": "off", "as_of_ms": 5}]}),
            "chat_log_chats" => {
                // Its second page has the one asked for.
                let first = params["after"].is_null();
                let id = if first { "other" } else { "c" };
                json!({"more": first, "chats": [{"id": id, "harness": "claude",
                    "conversation": listed, "title": "Kept", "created_ms": 1, "n": 7,
                    "at_ms": 9, "read_n": 2}]})
            }
            "chat_log_page" => json!({"more": true, "at": at(7), "rows": [
                row(1, "message", json!({"state": "read", "request": "r"})),
                row(2, "thinking", json!({})),
                row(3, "tool", json!({"data": {"input": "PRIVATE", "failed": true}})),
                row(4, "notice", json!({"data": {"what": "compacted"}})),
                row(5, "message", json!({"data": {"command": true}})),
                row(6, "reply", json!({"about": 1})),
                row(7, "message", json!({"text": "", "files":
                    [{"hash": "h", "size": 3, "media_type": "image/png"}]})),
                row(8, "message", json!({"data": {"unshown": true}})),
                row(9, "decision", json!({"about": 3, "text": "Bash", "data":
                    {"what": "decision", "call": "k1", "allowed": false, "by": "rule"}})),
                row(10, "decision", json!({"text": "Bash", "data":
                    {"what": "decision", "call": "k2", "allowed": true, "by": "owner"}})),
            ]}),
            "chat_log_changes" => json!({"rows": [row(8, "reply", json!({}))], "at": at(8),
                "gone": ["x"]}),
            "chat_log_file" => json!({"data": "AAAA"}),
            "delete_agent" if working.load(Ordering::Relaxed) => {
                json!({"deleted": false, "rejected": true, "reason": "It is working"})
            }
            "delete_agent" if off.load(Ordering::Relaxed) => json!({"deleted": false,
                "reason": "Its computer is off", "deletion": {"asked_ms": 1, "state": "waits"}}),
            "delete_agent" => json!({"deleted": true}),
            _ => json!({}),
        })
    });
    let fixture = fixture_of(Some(path.to_str().unwrap()), IDLE, true);
    let (mut socket, _, _) = pair(&fixture);

    // Once it is followed, it is told that any may have something new.
    let ask = json!({"type": "log", "request": "first", "action": "computers"});
    write(&mut socket, ask);
    let mut heard = HashSet::new();
    while heard.len() < 2 {
        let frame = next(&mut socket);
        if ["log", "log_result"].contains(&frame["type"].as_str().unwrap()) {
            assert!(frame["worker"].is_null(), "{frame}");
            heard.insert(frame["type"].to_string());
        }
    }
    let computers = log(&mut socket, "computers", json!({}));
    let computers = &computers["value"]["computers"];
    let place = json!({"epoch": "e", "rev": 7, "seen": 7, "before": [{"epoch": "d", "until": 3}]});
    assert_eq!(computers[0]["at"], place);
    assert_eq!(
        (&computers[1]["as_of"], &computers[1]["at"]),
        (&json!(5), &Value::Null)
    );

    let page = log(
        &mut socket,
        "page",
        json!({"worker": WORKER, "chat": "c", "limit": 7}),
    );
    let page = &page["value"];
    assert_eq!((&page["more"], &page["at"]), (&json!(true), &place));
    let rows = page["rows"].as_array().unwrap();
    let drawn = |row: &Value| {
        let message = &row["message"];
        let step = message["responses"][0].as_str();
        step.or(message["text"].as_str()).map(str::to_owned)
    };
    let texts: Vec<_> = rows.iter().map(drawn).collect();
    let words = |key: i64| Some(format!("words {key}"));
    assert_eq!(
        texts,
        [
            words(1),
            words(2),
            None,
            None,
            None,
            words(6),
            Some(String::new()),
            None,
            None,
            None
        ]
    );
    assert_eq!(
        (&rows[0]["message"]["id"], &rows[0]["request"]),
        (&json!("c.1"), &json!("r"))
    );
    assert_eq!(rows[0]["message"]["from"], "owner");
    assert_eq!(rows[1]["message"]["thinking"], json!([0]));
    assert_eq!(rows[5]["message"]["reply_to"], "c.1");
    assert_eq!(
        (&rows[2]["name"], &rows[2]["failed"]),
        (&json!("words 3"), &json!(true))
    );
    assert!(!page.to_string().contains("PRIVATE"), "a tool's input");
    assert!(!page.to_string().contains("words 8"), "an unshown prompt");
    assert_eq!(rows[3]["name"], "compacted");
    let rule = json!({"call": "k1", "allowed": false, "by": "rule"});
    assert_eq!(
        (&rows[8]["decision"], &rows[8]["about"]),
        (&rule, &json!(3))
    );
    // A subagent's call has no row to say its tool.
    assert!(rows[8]["name"].is_null() && rows[2]["decision"].is_null());
    assert_eq!(
        (&rows[9]["name"], &rows[9]["decision"]["by"]),
        (&json!("Bash"), &json!("owner"))
    );
    assert_eq!(rows[6]["files"][0]["mime"], "image/png");

    // The place goes back as it came.
    let ask = json!({"worker": WORKER, "at": place, "open": ["c"]});
    let changes = log(&mut socket, "changes", ask.clone());
    assert_eq!(worker.called("chat_log_changes")[0]["after"], at(7));
    let changes = &changes["value"];
    assert_eq!(
        (&changes["rows"][0]["n"], &changes["gone"][0]),
        (&json!(8), &json!("x"))
    );
    let file = json!({"worker": WORKER, "hash": "h", "offset": 0});
    assert_eq!(
        log(&mut socket, "file", file)["value"]["data"],
        json!("AAAA")
    );

    // Told once, until it asks again; one that never asked hears nothing.
    let (mut other, _, _) = pair(&fixture);
    let more = || worker.event(json!({"kind": "chat_log", "worker": WORKER}));
    more();
    assert_eq!(next_of(&mut socket, "log")["worker"], WORKER);
    more();
    // The next it hears is another computer's: the second was handled before it asks again.
    worker.event(json!({"kind": "chat_log", "worker": "off"}));
    assert_eq!(next_of(&mut socket, "log")["worker"], "off");
    assert_eq!(log(&mut socket, "changes", ask)["ok"], true);
    more();
    assert_eq!(next_of(&mut socket, "log")["worker"], WORKER);
    write(
        &mut other,
        json!({"type": "agents", "action": "project_colors", "request": "last", "args": {}}),
    );
    loop {
        let frame = next(&mut other);
        assert_ne!(frame["type"], "log");
        if frame["type"] == "agents_result" {
            break;
        }
    }

    // Refused, the owner is told why.
    let ask = json!({"worker": WORKER, "chat": "c"});
    let refused = log(&mut socket, "delete", ask);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["message"], "It is working. Nothing was deleted.");
    works.store(false, Ordering::Relaxed);
    // It waits: nothing is deleted yet.
    is_off.store(true, Ordering::Relaxed);
    let ask = json!({"worker": WORKER, "chat": "c"});
    let waits = log(&mut socket, "delete", ask);
    assert_eq!(
        waits["value"],
        json!({"deleted": false, "waits": true}),
        "{waits}"
    );
    is_off.store(false, Ordering::Relaxed);
    // Deleted by its conversation, though no agent lists it.
    let deleted = log(
        &mut socket,
        "delete",
        json!({"worker": WORKER, "chat": "c"}),
    );
    assert_eq!(deleted["value"]["deleted"], true, "{deleted}");
    let there = vendetta_protocol::worker_key(WORKER, &conversation).unwrap();
    let asked = json!({"agent": there});
    assert_eq!(
        worker.called("delete_agent"),
        [asked.clone(), asked.clone(), asked]
    );
    let refused = log(&mut socket, "delete", json!({"worker": WORKER}));
    assert_eq!(refused["ok"], false, "{refused}");
}

/// Each prompt of a chat several people have begins with a line naming who sent it.
#[test]
fn a_shared_chats_rows_say_whose_each_message_is_and_never_the_line_that_does() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let conversation = key("conversation", &["claude", "shared"]);
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let people = asked.clone();
    let _worker = Worker::serve(path.clone(), move |method, _| {
        let row = |key: i64, line: &str, origin: Value| {
            json!({"chat": "c", "key": key, "n": key, "rev": key, "kind": "message", "at_ms": key,
                "text": format!("Vendetta: from {line}.\nwords {key}"), "data": {"origin": origin}})
        };
        Reply::Ok(match method {
            "people" => {
                people.fetch_add(1, Ordering::Relaxed);
                json!({"me": {"name": "georgi", "display_name": "Georgi", "admin": true}, "people": []})
            }
            "chat_log" => json!({"computers": [{"worker": WORKER, "at": at(7)}]}),
            "chat_log_chats" => json!({"more": false, "chats": [{"id": "c", "harness": "claude",
                "conversation": conversation, "created_ms": 1, "n": 7, "at_ms": 9, "read_n": 0}]}),
            "chat_log_page" => json!({"more": false, "at": at(7), "rows": [
                row(1, "\"Georgi\"", Value::Null),
                row(2, "\"Ana\"", Value::Null),
                row(3, "\"Ana\"", json!({"kind": "person", "name": "Ana"})),
                row(4, "\"Ana\" (agent \"Shopper\")", Value::Null),
                row(5, "\"Georgi\" (agent \"Helper\")", json!({"kind": "agent", "name": "Helper"})),
                row(6, "\"Georgi\"", json!({"kind": "worker", "name": "Team update"})),
                // His own words, of which the worker remembers only that Ana said the same.
                row(7, "\"Georgi\"", json!({"kind": "person", "name": "Ana"})),
            ]}),
            _ => json!({}),
        })
    });
    let fixture = fixture_of(Some(path.to_str().unwrap()), IDLE, true);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type": "log", "request": "page", "action": "page",
            "args": {"worker": WORKER, "chat": "c"}}),
    );
    let page = loop {
        let answer = next(&mut socket);
        if answer["type"] == "log_result" {
            break answer;
        }
    };
    let rows = page["value"]["rows"].as_array().unwrap();
    let texts: Vec<_> = rows
        .iter()
        .map(|row| row["message"]["text"].clone())
        .collect();
    let words: Vec<_> = (1..=7).map(|key| json!(format!("words {key}"))).collect();
    assert_eq!(texts, words);
    let whose: Vec<_> = rows
        .iter()
        .map(|row| {
            let origin = &row["message"]["origin"];
            json!([origin["kind"], origin["name"], origin["via"]["name"]])
        })
        .collect();
    assert_eq!(
        whose,
        [
            json!([null, null, null]),
            json!(["person", "Ana", null]),
            json!(["person", "Ana", null]),
            json!(["person", "Ana", "Shopper"]),
            json!(["agent", "Helper", null]),
            json!(["worker", "Team update", null]),
            json!([null, null, null]),
        ]
    );
    assert_eq!(asked.load(Ordering::Relaxed), 1, "asked once, and kept");
}
