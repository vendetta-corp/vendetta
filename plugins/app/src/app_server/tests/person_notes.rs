//! Notes between people in a shared chat, through the whole plugin against
//! the sandbox stand-in as Ana's worker, its agent shared with Bob, and a
//! push service on loopback a browser's key subscribes to.

use super::plugin::*;
use super::sandbox::*;
use super::*;

fn ana() -> Value {
    json!({"name": "ana", "display_name": "Ana"})
}

fn bob() -> Value {
    json!({"name": "bob", "display_name": "Bob"})
}

#[derive(Default)]
struct Notes {
    notes: Vec<Value>,
    muted: bool,
}

/// Records a note, as the worker does, and says so to subscribers.
fn note(
    notes: &Mutex<Notes>,
    worker: Option<&Worker>,
    by: Value,
    text: &str,
    mentions: Value,
) -> Value {
    let now = crate::app_devices::now_ms();
    let note = {
        let mut notes = notes.lock().unwrap();
        let note = json!({"id": now * 1000 + notes.notes.len() as i64, "at_ms": now, "from": by,
                          "text": text, "mentions": mentions});
        notes.notes.push(note.clone());
        note
    };
    if let Some(worker) = worker {
        worker.event(json!({"kind": "person_notes", "conversation_key": conversation_key()}));
    }
    note
}

fn with_me(person: Value) -> Value {
    let mut person = person;
    person["me"] = json!(true);
    person
}

/// The app lists the chat's people without this person; a note goes
/// through `add_person_note`, never `send_message`; Bob's note mentioning
/// Ana reaches the chat and pushes "Bob: …" opening it; Ana's own note, one
/// for someone else, and one in a muted chat push nothing.
#[test]
fn notes_between_people_reach_the_chat_and_push_only_for_this_person() {
    let notes = Arc::new(Mutex::new(Notes::default()));
    let held = notes.clone();
    // The worker, once started: the stand-in's own notes say so to subscribers.
    let worker_cell: Arc<std::sync::OnceLock<Arc<Worker>>> = Arc::default();
    let cell = worker_cell.clone();
    let (plugin, worker) = sandbox_plugin(
        Arc::new(Mutex::new(Sandbox::default())),
        move |sandbox, method, params| {
            let key = conversation_key();
            Some(Reply::Ok(match method {
                "list_agents" => {
                    let mut agent = sandbox.agent();
                    agent["shares"] = json!([{"id": "s-1", "person": "bob", "name": "Bob"}]);
                    agent["muted"] = json!(held.lock().unwrap().muted);
                    json!({ "agents": [agent] })
                }
                "people" => {
                    let mut me = ana();
                    me["admin"] = json!(true);
                    let mut other = bob();
                    other["admin"] = json!(false);
                    other["state"] = json!("linked");
                    json!({"me": me, "people": [other]})
                }
                "chat_people" => {
                    assert_eq!(params, &json!({ "conversation_key": key }));
                    json!({"people": [with_me(ana()), bob()]})
                }
                "person_notes" if params["conversation_key"] != json!(key) => {
                    return Some(Reply::Err(
                        "not_shared: only a shared chat has notes between people".into(),
                    ));
                }
                "person_notes" => json!({"notes": held.lock().unwrap().notes}),
                "add_person_note" => {
                    assert_eq!(params["conversation_key"], json!(key));
                    let mentions: Vec<Value> = params["mentions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|name| if name == "bob" { bob() } else { with_me(ana()) })
                        .collect();
                    let text = params["text"].as_str().unwrap();
                    let note = note(
                        &held,
                        cell.get().map(|w| &**w),
                        with_me(ana()),
                        text,
                        json!(mentions),
                    );
                    json!({ "note": note })
                }
                _ => return None,
            }))
        },
        None,
    );
    let _ = worker_cell.set(worker.clone());
    let (mut socket, _, snapshot) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    let key = snapshot["features"]["web_push_key"].clone();
    let chat = topic(&mut socket, &snapshot, &mut seen, "the chat", |t| {
        t["title"] == "Shopping"
    })["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (endpoint, pushes) = crate::web_push::tests::stand_in(vec![201; 8]);
    let browser = crate::web_push::tests::browser(&endpoint);
    write(
        &mut socket,
        json!({"type": "web_push_subscribe", "key": key, "subscription": {
            "endpoint": endpoint, "expirationTime": null,
            "keys": {"p256dh": browser.subscription.p256dh, "auth": browser.subscription.auth}}}),
    );
    socket.until(&mut seen, "web_push_registered", |f| {
        f["type"] == "web_push_registered"
    });

    write(
        &mut socket,
        json!({"type": "notes", "request": "p1", "action": "people", "args": {"topic": chat}}),
    );
    let people = socket.until(&mut seen, "people", |f| {
        f["type"] == "notes_result" && f["request"] == "p1"
    });
    assert!(people["ok"] == true, "{people}");
    assert_eq!(people["value"], json!({"topic": chat, "people": [bob()]}));

    write(
        &mut socket,
        json!({"type": "notes", "request": "a1", "action": "add",
               "args": {"topic": chat, "text": "Grab oat milk @Bob", "mentions": ["bob"]}}),
    );
    let added = socket.until(&mut seen, "the note's result", |f| {
        f["type"] == "notes_result" && f["request"] == "a1"
    });
    assert_eq!(added["ok"], true, "{added}");
    let mine = socket.until(&mut seen, "the note", |f| {
        f["type"] == "message" && f["message"]["note"].is_object()
    })["message"]
        .clone();
    assert_eq!(mine["text"], "Grab oat milk @Bob");
    assert!(
        mine["from"] == "owner" && mine["topic"] == json!(chat),
        "{mine}"
    );
    assert_eq!(
        mine["note"],
        json!({"by": with_me(ana()), "mentions": [bob()]})
    );
    assert_eq!(
        worker.called("add_person_note"),
        [
            json!({"conversation_key": conversation_key(), "text": "Grab oat milk @Bob",
                "mentions": ["bob"]})
        ]
    );
    assert!(worker.called("send_message").is_empty());

    note(
        &notes,
        Some(&worker),
        bob(),
        "Got it @Ana",
        json!([with_me(ana())]),
    );
    let theirs = socket.until(&mut seen, "Bob's note", |f| {
        f["type"] == "message" && f["message"]["text"] == "Got it @Ana"
    })["message"]
        .clone();
    assert_eq!(
        theirs["note"],
        json!({"by": bob(), "mentions": [with_me(ana())]})
    );
    // The first push is Bob's: Ana's own note pushed nothing.
    let (_, body) = pushes.recv_timeout(PATIENCE).unwrap();
    let notice: Value =
        serde_json::from_slice(&crate::web_push::tests::decrypt(browser, &body)).unwrap();
    assert_eq!(
        (&notice["title"], &notice["subtitle"]),
        (&json!("Shopping"), &json!("groceries"))
    );
    assert_eq!(notice["body"], "Bob: Got it @Ana");
    assert!(
        notice["message"].is_string() || notice["message"].is_number(),
        "{notice}"
    );
    assert_eq!(notice["topic"], json!(chat));
    // A new key, so the next push reads too.
    let second = crate::web_push::tests::browser(&endpoint);
    write(
        &mut socket,
        json!({"type": "web_push_subscribe", "key": key, "subscription": {
            "endpoint": endpoint, "expirationTime": null,
            "keys": {"p256dh": second.subscription.p256dh, "auth": second.subscription.auth}}}),
    );
    socket.until(&mut seen, "web_push_registered", |f| {
        f["type"] == "web_push_registered"
    });

    note(
        &notes,
        Some(&worker),
        bob(),
        "Note to self, really",
        json!([bob()]),
    );
    socket.until(&mut seen, "the note for someone else", |f| {
        f["type"] == "message" && f["message"]["text"] == "Note to self, really"
    });
    notes.lock().unwrap().muted = true;
    worker.emit("agents");
    socket.until(&mut seen, "the muted chat", |f| {
        f["type"] == "topic" && f["topic"]["id"] == json!(chat) && f["topic"]["muted"] == true
    });
    // Frames from before muting say it unmuted: only one after the next
    // change tells the server unmuted it again.
    seen.retain(|f| !(f["type"] == "topic" && f["topic"]["id"] == json!(chat)));
    note(
        &notes,
        Some(&worker),
        bob(),
        "Muted @Ana",
        json!([with_me(ana())]),
    );
    socket.until(&mut seen, "the muted note", |f| {
        f["type"] == "message" && f["message"]["text"] == "Muted @Ana"
    });
    // Unmuted again, the next note for Ana pushes: it is the next push there is.
    notes.lock().unwrap().muted = false;
    worker.emit("agents");
    socket.until(&mut seen, "the unmuted chat", |f| {
        f["type"] == "topic" && f["topic"]["id"] == json!(chat) && f["topic"]["muted"] != true
    });
    note(
        &notes,
        Some(&worker),
        bob(),
        "Back @Ana",
        json!([with_me(ana())]),
    );
    let (_, body) = pushes.recv_timeout(PATIENCE).unwrap();
    let notice: Value =
        serde_json::from_slice(&crate::web_push::tests::decrypt(second, &body)).unwrap();
    assert_eq!(
        notice["body"], "Bob: Back @Ana",
        "a note for someone else or a muted one pushed"
    );
}
