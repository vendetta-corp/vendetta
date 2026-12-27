//! Notes between people in a chat one worker shares, from the app of another of
//! the owner's workers: read and written where they are kept, as that worker's
//! person, told to the owner's workers alone, and by nobody who may not read
//! them on their own worker.

use super::*;
use crate::world::{people, sandbox::Host, worker_agents::scripted_plugin};
use vendetta_protocol::{Event, Topic};

const PROJECT: &str = "box";

/// Has `project` shared with ana, whom the worker of `state` knows.
fn shared_with_ana(state: &std::path::Path) {
    people::registry(state, &[("ana", "Ana")]);
    let share = json!({"id": "s1", "project": PROJECT, "person": "ana", "created_ms": 1});
    let path = state.join("shares.json");
    std::fs::write(&path, json!({ "shares": [share] }).to_string()).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

/// A worker with a plugin of the owner's own, which does not speak for them.
fn with_plugin(name: &str) -> Worker {
    let (dir, instance) = crate::world::worker::folders(name);
    let path = dir.path().to_path_buf();
    let config = scripted_plugin(&instance, &path);
    let worker =
        crate::world::worker::Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    Worker(worker, std::sync::OnceLock::new(), None)
}

/// `value`'s notes, as `(text, from, whether by this person, mentions this person)`.
fn read(value: &Value) -> Vec<(String, String, bool, bool)> {
    let notes = value["notes"].as_array().unwrap();
    notes
        .iter()
        .map(|note| {
            let mentions = note["mentions"].as_array().unwrap();
            (
                note["text"].as_str().unwrap().to_owned(),
                note["from"]["name"].as_str().unwrap().to_owned(),
                note["from"]["me"] == true,
                mentions.iter().any(|person| person["me"] == true),
            )
        })
        .collect()
}

#[test]
fn notes_between_people_work_from_another_workers_app_and_stay_where_they_are_kept() {
    let coordinator = Coordinator::start("");
    let a = with_plugin("a");
    let (dir, instance) = crate::world::worker::folders("b");
    shared_with_ana(&instance.run(vendetta_protocol_rt::state_directory));
    let path = dir.path().to_path_buf();
    let config = "[people]\nmaster = false\n";
    let b =
        crate::world::worker::Worker::start_in(instance, &path, Some(dir), config, None).unwrap();
    let b = Worker(b, std::sync::OnceLock::new(), None);
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    // Another of the owner's workers, and one on a host that one made.
    let maker = StandIn::join(&coordinator, "maker");
    let link_maker = maker.link(&coordinator, refuse_all());
    let lab = contained::made(&coordinator, &maker, &link_maker, "lab");
    let made = lab.link(&coordinator, refuse_all());

    let inner = vendetta_protocol::conversation_key("inside", "claude", 7, "11", "session");
    let own = vendetta_protocol::sandbox_key(PROJECT, &inner).unwrap();
    let wrapped = vendetta_protocol::worker_key(&b_id, &own).unwrap();
    // The owner's app on A, on its connection.
    let app = a.0.run(|| {
        let host = vendetta_agents::terminals::terminal::open(Some(a.0.dir.join("no-tmux")));
        crate::control::methods::Control::new(host.unwrap())
            .supervised(|| true)
            .relays_owner(|| true)
    });
    let app = std::cell::RefCell::new(app);
    let on_a = |method: &str, params: Value| a.0.run(|| app.borrow_mut().call(method, params));
    let chat = json!({"conversation_key": wrapped});
    let deadline = Instant::now() + WAIT;
    let people = loop {
        match on_a("chat_people", chat.clone()) {
            Ok(people) => break people,
            Err(error) => assert!(Instant::now() < deadline, "A reaches B: {error:#}"),
        }
    };
    let me = people::admin();
    let shown: Vec<_> = people["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|person| {
            (
                person["name"].as_str().unwrap(),
                person["display_name"].as_str().unwrap(),
                person["me"] == true,
            )
        })
        .collect();
    assert_eq!((shown[0].0, shown[0].2), (me.as_str(), true), "{shown:?}");
    assert_eq!(shown[1..], [("ana", "Ana", false)]);

    // Written from A, as the owner: kept on B alone, and told to A.
    let news = a.0.subscribed(&[Topic::Transcripts]);
    let told = |worker: &vendetta_protocol_rt::Client| {
        let written = Event::PersonNotes {
            conversation_key: wrapped.clone(),
        };
        wait(
            || "the note's event reaches A".into(),
            || {
                let event = worker.next_event(Duration::from_millis(200)).unwrap();
                (event.as_ref() == Some(&written)).then_some(())
            },
        );
    };
    let add = |text: &str, mentions: Value| {
        on_a(
            "add_person_note",
            json!({"conversation_key": wrapped, "text": text, "mentions": mentions}),
        )
    };
    let added = add("Look at this @Ana", json!(["ana"])).unwrap();
    assert_eq!(added["note"]["from"]["me"], true, "{added}");
    told(&news);
    assert!(b.state().join("person-notes").exists());
    assert!(!a.state().join("person-notes").exists(), "A kept a copy");

    // Ana reads it over her own link, and answers.
    let mut ana = people::Linked::to_admin(&b.0, "ana", "ana");
    let hers = json!({"conversation_key": own});
    let mine = ("Look at this @Ana".to_owned(), me.clone());
    let seen = ana.call("person_notes", hers).unwrap();
    assert_eq!(
        read(&seen),
        [(mine.0.clone(), mine.1.clone(), false, true)],
        "{seen}"
    );
    ana.call(
        "add_person_note",
        json!({"conversation_key": own, "text": "Done", "mentions": [me]}),
    )
    .unwrap();
    told(&news);
    let both = on_a("person_notes", chat.clone()).unwrap();
    assert_eq!(
        read(&both),
        [
            (mine.0, mine.1, true, false),
            ("Done".to_owned(), "ana".to_owned(), false, true)
        ],
        "{both}"
    );

    // Refused as on B itself, keeping nothing.
    let refused = |result: Result<Value>| format!("{:#}", result.unwrap_err());
    let stranger = refused(add("Hi @Carol", json!(["carol"])));
    assert!(stranger.contains("not_in_chat: "), "{stranger}");
    let other = vendetta_protocol::sandbox_key("other", &inner).unwrap();
    let other = json!({"conversation_key": vendetta_protocol::worker_key(&b_id, &other).unwrap()});
    let alone = refused(on_a("person_notes", other));
    assert!(alone.contains("not_shared: "), "{alone}");
    // An agent of A's, the owner's terminal, and a plugin that does not speak
    // for the owner read and write none.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let calls = [
        ("chat_people", chat.clone()),
        ("person_notes", chat.clone()),
        (
            "add_person_note",
            json!({"conversation_key": wrapped, "text": "Psst", "mentions": ["ana"]}),
        ),
    ];
    for (method, params) in calls.clone() {
        for result in [
            a.0.as_agent(&caller, method, params.clone()),
            a.try_owner(method, params.clone()),
        ] {
            let said = refused(result);
            assert!(
                said.contains("only available to plugins"),
                "{method}: {said}"
            );
        }
        let said = refused(a.0.plugin_call(Some((method, params))));
        assert!(said.starts_with("owner_only: "), "{method}: {said}");
    }
    // Nor does the worker of a made host, which hears of none.
    for (method, params) in calls {
        let call = json!({"key": wrapped, "history": false, "method": method, "params": params});
        let said = refused(made.call("fleet_call", call));
        assert!(said.starts_with("provisioned_host: "), "{method}: {said}");
    }
    let notes = |linked: &Linked| {
        let events = linked.events.lock().unwrap().clone();
        let notes = (events.into_iter()).filter(|event| matches!(event, Event::PersonNotes { .. }));
        notes.collect::<Vec<_>>()
    };
    // Told in the order of their names, so the made host's would be there by now.
    wait(
        || "the owner's other worker hears of both notes".into(),
        || (notes(&link_maker).len() == 2).then_some(()),
    );
    assert_eq!(notes(&made), []);
    assert_eq!(on_a("person_notes", chat.clone()).unwrap(), both);

    // Asked again after a cut, a note is written once.
    let again = json!({"key": wrapped, "method": "add_person_note", "request_id": "once",
        "params": {"conversation_key": wrapped, "text": "Once @Ana", "mentions": ["ana"]}});
    let first = link_maker.call("fleet_call", again.clone()).unwrap();
    assert_eq!(link_maker.call("fleet_call", again).unwrap(), first);
    let texts: Vec<_> = read(&on_a("person_notes", chat.clone()).unwrap())
        .into_iter()
        .map(|note| note.0)
        .collect();
    assert_eq!(texts, ["Look at this @Ana", "Done", "Once @Ana"]);

    // Out of reach: said so, and nothing is written.
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    let away = refused(add("Later @Ana", json!(["ana"])));
    assert!(away.contains("worker_unreachable: "), "{away}");
}

/// The agent of a project B shares with ana, in B's sandbox, as A lists it:
/// marked with who sees it, live and in the history, until B shares it no more.
#[test]
fn another_workers_shared_chat_says_who_sees_it() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let host = Host::start("b", &[PROJECT], "[people]\nmaster = false\n");
    let b = &host.worker;
    people::registry(&b.state(), &[("ana", "Ana")]);
    wait(
        || "B knows ana".into(),
        || (b.call("people", json!({})).unwrap()["people"][0]["name"] == "ana").then_some(()),
    );
    host.create(PROJECT);
    let _inviting = coordinator.inviting.lock().unwrap();
    b.enroll(&coordinator.url, &coordinator.invite("b"), Some("b"), &[])
        .unwrap();
    let id = b.linked_to(&coordinator.world, "b");
    let cwd = &host.repos[PROJECT];
    let made = json!({"project": PROJECT, "provider": "fixture", "cwd": cwd});
    b.call("create_agent", made).unwrap();

    // What A lists of B's agent, by `list`: its marks.
    let marks = |method: &str, list: &str| {
        let listed = a.call(method, json!({}));
        let entries = listed[list].as_array()?;
        let entry = entries.iter().find(|entry| entry["worker"]["id"] == id)?;
        Some(entry["shares"].clone())
    };
    let shown = |mark: Value| {
        for (method, list) in [("list_agents", "agents"), ("list_history", "entries")] {
            wait(
                || {
                    format!(
                        "A's {method} says {mark}: {:?}; B lists {}",
                        marks(method, list),
                        b.call(method, json!({})).unwrap()
                    )
                },
                || (marks(method, list)? == mark).then_some(()),
            );
        }
    };
    shown(Value::Null);
    let owner = b.owner();
    let share = json!({"project": PROJECT, "person": "ana"});
    let given = b.as_agent(&owner, "share", share).unwrap();
    let share = given["share"]["id"].clone();
    shown(json!([{"id": share, "person": "ana", "name": "Ana"}]));
    b.as_agent(&owner, "unshare", json!({"id": share})).unwrap();
    shown(Value::Null);
}
