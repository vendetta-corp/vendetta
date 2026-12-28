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
    let asked = Arc::new(AtomicUsize::new(0));
    let counts = asked.clone();
    let _link = b.link_listing(
        &coordinator,
        Arc::new(move |method, _| {
            counts.fetch_add(1, Ordering::SeqCst);
            lists(method)
        }),
    );
    let asker = a.link_listing(&coordinator, Arc::new(|method, _| lists(method)));
    let before = asked.load(Ordering::SeqCst);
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
    assert_eq!(asked.load(Ordering::SeqCst), before, "it was asked");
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
#[test]
fn the_others_hear_of_a_change_once_it_can_be_read() {
    let coordinator = Coordinator::start("");
    let (a, b) = (
        StandIn::join(&coordinator, "a"),
        StandIn::join(&coordinator, "b"),
    );
    let texts = Arc::new(Mutex::new(vec!["Tea"]));
    let said = texts.clone();
    let link = b.link_listing(
        &coordinator,
        Arc::new(move |method, _| match method {
            "alerts" => {
                let texts = said.lock().unwrap();
                let alerts = texts.iter().map(|text| json!({"id": 1, "text": text}));
                Ok(json!({"alerts": alerts.collect::<Vec<_>>()}))
            }
            _ => lists(method),
        }),
    );
    let asker = a.link(&coordinator, refuse_all());
    let hears = |event: Event| {
        wait(
            || format!("{event:?} is heard"),
            || asker.events.lock().unwrap().contains(&event).then_some(()),
        );
    };
    asker.events.lock().unwrap().clear();
    texts.lock().unwrap().push("Bread");
    link.link.event(&Event::Alerts);
    link.link.event(&Event::Sandboxes);
    hears(Event::Sandboxes);
    assert!(!asker.events.lock().unwrap().contains(&Event::Alerts));
    link.happened(Event::Alerts);
    hears(Event::Alerts);
    let read = read(&asker, "alerts", json!({}));
    let alerts = read[0]["result"]["alerts"].as_array().unwrap();
    assert_eq!(alerts.len(), 2, "{read:?}");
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
