//! What a worker reads of the others' lists: the coordinator answers from what
//! each told it (`joined.rs`), and asks none.

use super::*;
use vendetta_protocol::{Event, conversation_key, peer_key, worker_key};

const LISTS_OF_OTHERS: &[(&str, &str)] = &[
    ("list_history", "entries"),
    ("overview", "running"),
    ("list_projects", "projects"),
    ("project_files", "files"),
    ("alerts", "alerts"),
    ("live", "activities"),
    ("agent_notes", "notes"),
];

fn own(name: &str) -> String {
    conversation_key("boot", "claude", 7, "11", name)
}

/// Two conversations of the worker's own, the newest last, and one of a person's
/// who shares with it.
fn rows() -> Vec<Value> {
    let row = |key: &str, updated: i64| {
        json!({"id": "h", "conversation_key": key, "process_key": key, "title": "t",
            "updated_ms": updated})
    };
    let theirs = peer_key("maya", &own("theirs")).unwrap();
    vec![row(&own("old"), 1), row(&theirs, 2), row(&own("new"), 3)]
}

fn lists(method: &str) -> Result<Value> {
    Ok(match method {
        "list_agents" => json!({"agents": []}),
        "list_history" => json!({"entries": rows()}),
        "overview" => json!({"attention": [], "running": rows(), "ready": [], "ended": []}),
        "list_projects" => json!({"projects": [{"id": "p", "places": []}]}),
        "project_files" => json!({"files": [{"folder": "/shop", "agents": []}]}),
        "alerts" => json!({"alerts": [{"id": 1, "text": "Tea"}]}),
        "live" => json!({"activities": [{"id": "bake", "title": "t"}]}),
        "agent_notes" => json!({"notes": [{"id": 1, "conversation_key": own("new"),
            "text": "said"}]}),
        "notifications" => json!({"notifications": []}),
        "pictures" => json!({"pictures": []}),
        _ => bail!("not served: {method}"),
    })
}

/// The others' `method` as `asker` reads it, one entry for each worker.
fn read(asker: &Linked, method: &str, params: Value) -> Vec<Value> {
    let asked = json!({"method": method, "params": params});
    let listed = asker.call("fleet_list", asked).unwrap();
    listed["workers"].as_array().unwrap().clone()
}

#[test]
fn the_others_lists_are_read_with_none_of_them_asked() {
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    // Over the link: its own threads that tell its lists ask them too.
    let asked = Arc::new(AtomicUsize::new(0));
    let counts = asked.clone();
    let _link = b.link_listing(
        &coordinator,
        Arc::new(move |method, _| {
            let telling = thread::current();
            if !["stand-in lists", "stand-in agents"].contains(&telling.name().unwrap_or("")) {
                counts.fetch_add(1, Ordering::SeqCst);
            }
            lists(method)
        }),
    );
    let asker = a.link_listing(&coordinator, Arc::new(|method, _| lists(method)));
    let key = |name: &str| json!(worker_key(&b.id, &own(name)).unwrap());
    for (method, list) in LISTS_OF_OTHERS {
        let read = read(&asker, method, json!({}));
        let [only] = &read[..] else {
            panic!("{method}: not the other's alone: {read:?}");
        };
        assert_eq!(only["id"], b.id, "{method}");
        let rows = only["result"][list].as_array().unwrap();
        let keys: Vec<_> = rows
            .iter()
            .map(|row| row["conversation_key"].clone())
            .collect();
        match *method {
            // A person's agent is of the worker they share with alone.
            "list_history" => assert_eq!(keys, [key("new"), key("old")]),
            "overview" => assert_eq!(keys, [key("old"), key("new")]),
            _ => assert_eq!(rows.len(), 1, "{method}: {only}"),
        }
    }
    let newest = read(&asker, "list_history", json!({"limit": 1}));
    let newest = newest[0]["result"]["entries"].as_array().unwrap();
    assert_eq!(newest.len(), 1);
    assert_eq!(newest[0]["conversation_key"], key("new"));
    assert_eq!(asked.load(Ordering::SeqCst), 0, "it was asked");
}

/// An agent that runs is in the list, however long it has been idle; the rows left go newest first.
#[test]
fn a_running_agent_stays_when_the_history_is_cut() {
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    let row = |name: &str, updated: i64, exited: bool| {
        json!({"id": "h", "conversation_key": own(name), "process_key": own(name), "title": "t",
            "updated_ms": updated, "exited": exited})
    };
    let mut rows = vec![row("idle", 1, false)];
    rows.extend((2..=300).map(|at| row(&format!("ended-{at}"), at, true)));
    let history = json!({"entries": rows});
    let answer: Answer = Arc::new(move |method, _| match method {
        "list_history" => Ok(history.clone()),
        _ => lists(method),
    });
    let _link = b.link_listing(&coordinator, answer);
    let asker = a.link_listing(&coordinator, Arc::new(|method, _| lists(method)));
    let key = |name: &str| json!(worker_key(&b.id, &own(name)).unwrap());
    for (params, most) in [(json!({}), 256), (json!({"limit": 2}), 2)] {
        let read = read(&asker, "list_history", params);
        let entries = read[0]["result"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), most);
        assert_eq!(entries[0]["conversation_key"], key("ended-300"));
        assert_eq!(entries[most - 1]["conversation_key"], key("idle"));
    }
}

/// Its rows are missing, not none.
#[test]
fn a_linked_worker_that_told_no_list_is_named_with_why() {
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    let asker = a.link(&coordinator, refuse_all());
    let _link = b.link(&coordinator, Arc::new(|method, _| lists(method)));
    for (method, _) in LISTS_OF_OTHERS {
        let read = read(&asker, method, json!({}));
        assert_eq!(read.len(), 1, "{method}: {read:?}");
        assert_eq!(read[0]["name"], "b", "{method}");
        let why = read[0]["error"].as_str().expect(method);
        assert!(why.contains("not told this list"), "{method}: {why}");
        assert!(read[0]["result"].is_null(), "{method}: {read:?}");
    }
}

/// One that read as the worker's own event came would keep the list from before.
/// A contained worker hears of none, then either.
#[test]
fn the_others_hear_of_each_list_once_after_its_copy_changed() {
    const LISTS: &[(Event, &str)] = &[
        (Event::History, "list_history"),
        (Event::ProjectFiles, "project_files"),
        (Event::Alerts, "alerts"),
        (Event::Live, "live"),
        (Event::Notes, "agent_notes"),
    ];
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    let asker = a.link(&coordinator, refuse_all());
    let lab = super::contained::made(&coordinator, &a, &asker, "lab");
    let contained = lab.link(&coordinator, refuse_all());
    let changed = Arc::new(AtomicBool::new(false));
    let is = changed.clone();
    let link = b.link_listing(
        &coordinator,
        Arc::new(move |method, _| {
            let text = if is.load(Ordering::SeqCst) {
                "AFTER"
            } else {
                "before"
            };
            Ok(match method {
                "list_history" => json!({"entries": [{"id": "h", "conversation_key": own("new"),
                    "process_key": own("new"), "title": text, "updated_ms": 1}]}),
                "project_files" => json!({"files": [{"folder": text, "agents": []}]}),
                "alerts" => json!({"alerts": [{"id": 1, "text": text}]}),
                "live" => json!({"activities": [{"id": "bake", "title": text}]}),
                "agent_notes" => json!({"notes": [{"id": 1, "conversation_key": own("new"),
                    "text": text}]}),
                _ => return lists(method),
            })
        }),
    );
    let heard = |linked: &Linked, event: &Event| {
        let events = linked.events.lock().unwrap();
        events.iter().filter(|heard| *heard == event).count()
    };
    let hears = |linked: &Linked, event: &Event| {
        wait(
            || format!("{event:?} is heard"),
            || (heard(linked, event) > 0).then_some(()),
        );
    };
    for linked in [&asker, &contained] {
        linked.events.lock().unwrap().clear();
    }
    changed.store(true, Ordering::SeqCst);
    for (event, _) in LISTS {
        link.link.event(event);
    }
    link.link.event(&Event::Sandboxes);
    hears(&asker, &Event::Sandboxes);
    for (event, method) in LISTS {
        assert_eq!(heard(&asker, event), 0, "{method} before its copy changed");
        link.happened(event.clone());
        hears(&asker, event);
        let read = read(&asker, method, json!({}));
        let of_b = read.iter().find(|worker| worker["id"] == b.id).unwrap();
        assert!(
            of_b["result"].to_string().contains("AFTER"),
            "{method}: {of_b}"
        );
    }
    // Comes after all the lists' events, to both.
    link.link.event(&Event::Projects);
    for linked in [&asker, &contained] {
        hears(linked, &Event::Projects);
    }
    for (event, method) in LISTS {
        assert_eq!(heard(&asker, event), 1, "{method}");
    }
    let mut events = contained.events.lock().unwrap().clone();
    // The coordinator's own word that its registry changed comes any time.
    events.retain(|event| *event != Event::Workers);
    assert_eq!(events, [Event::Projects]);
}

/// Its worker's list may still have it: whoever deleted it reads the history next.
#[test]
fn a_conversation_another_worker_deleted_is_gone_at_once() {
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    let _link = b.link_listing(
        &coordinator,
        Arc::new(|method, params| match method {
            "delete_agent" => Ok(json!({"agent": params["agent"], "deleted": true})),
            _ => lists(method),
        }),
    );
    let asker = a.link(&coordinator, refuse_all());
    let key = worker_key(&b.id, &own("old")).unwrap();
    let delete = json!({"key": key, "method": "delete_agent",
        "params": {"agent": key, "exited": true}});
    asker.call("fleet_call", delete).unwrap();
    let read = read(&asker, "list_history", json!({}));
    let entries = read[0]["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{read:?}");
    assert_ne!(entries[0]["conversation_key"], key);
}

/// The messaging a worker runs shows the agents of every computer, so it reads every computer's
/// harnesses, also of one that is off or while the coordinator is; the rest reads its own.
#[test]
fn a_worker_reads_the_harnesses_of_every_computer_for_its_messaging() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = StandIn::join(&coordinator, "b");
    let listed = |id: &str| {
        json!({"harnesses": [{"id": id, "name": id, "capabilities": [], "launchable": true,
            "icon": {"glyph": "x", "fallback": "x", "color": "#000000"}}]})
    };
    let answer = |has: Value| -> Answer {
        Arc::new(move |method, _| match method {
            "harnesses" => Ok(has.clone()),
            _ => lists(method),
        })
    };
    let partial = || a.call("harnesses", json!({"fleet": true}))["partial"] == true;
    let follows = a.0.subscribed(&[vendetta_protocol::Topic::Harnesses]);
    // Linked, it has not told its own yet.
    let link = b.link_listing(&coordinator, Arc::new(|method, _| lists(method)));
    a.join(&coordinator, "a");
    wait(|| "B's are missing".into(), || partial().then_some(()));
    link.close();
    let link = b.link_listing(&coordinator, answer(listed("theirs")));
    let ids = |params: Value| -> Vec<String> {
        let read = a.call("harnesses", params);
        let rows = read["harnesses"].as_array().unwrap().iter();
        rows.map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let every = || ids(json!({"fleet": true}));
    let has = |id: &str| every().iter().any(|listed| listed == id);
    wait(|| format!("{:?}", every()), || has("theirs").then_some(()));
    let own = ids(json!({}));
    assert!(!own.contains(&"theirs".to_owned()), "{own:?}");
    assert!(!partial());
    assert_eq!(every()[..own.len()], own);

    // Another starts there: the worker's messaging hears it, once it can read it.
    while let Ok(Some(_)) = follows.next_event(Duration::from_millis(700)) {}
    link.close();
    let link = b.link_listing(&coordinator, answer(listed("later")));
    wait(
        || format!("{:?}", every()),
        || {
            let heard = follows.next_event(Duration::from_millis(200)).unwrap();
            (heard == Some(Event::Harnesses) && has("later")).then_some(())
        },
    );

    // That computer is off, then the coordinator.
    link.close();
    assert!(has("later"));
    coordinator.cut();
    wait(
        || "the link is down".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    assert!(has("later"));
    assert_eq!(ids(json!({})), own);
}

/// A contained host tells no harnesses. A read of the harnesses that names nobody is therefore
/// no word that this worker is alone: the host's agents stay listed.
#[test]
fn a_read_of_the_harnesses_leaves_a_contained_hosts_agents_listed() {
    let coordinator = Coordinator::start("");
    let maker = StandIn::join(&coordinator, "maker");
    let link = maker.link_listing(&coordinator, Arc::new(|method, _| lists(method)));
    let lab = super::contained::made(&coordinator, &maker, &link, "lab");
    link.close();
    let agent = json!({"agents": [{"conversation_key": own("boxed"), "process_key": own("boxed"),
        "provider": "claude", "cwd": "/", "title": "t"}]});
    let _lab = lab.link_listing(
        &coordinator,
        Arc::new(move |method, _| match method {
            "list_agents" => Ok(agent.clone()),
            _ => lists(method),
        }),
    );
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let boxed = json!(worker_key(&lab.id, &own("boxed")).unwrap());
    let has = || {
        let listed = a.call("list_agents", json!({}));
        let mut rows = listed["agents"].as_array().unwrap().iter();
        rows.any(|row| row["conversation_key"] == boxed)
    };
    wait(
        || "the host's agent is listed".into(),
        || has().then_some(()),
    );
    a.call("harnesses", json!({"fleet": true}));
    assert!(has(), "the host's agent is gone");
}
