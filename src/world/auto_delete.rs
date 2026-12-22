//! Auto-delete through the worker (once `tests/auto_delete.py`): keeping and
//! its refusals, the dry run, and the worker's pass deleting what is due as
//! a confirmed deletion does, and nothing else.

use super::*;
use std::collections::HashMap;

const DAY: i64 = 24 * 60 * 60 * 1000;
const HOUR: i64 = 60 * 60 * 1000;

fn conversation(session: &str) -> String {
    vendetta_protocol::conversation_key("", "fixture", 0, "", session)
}

#[test]
fn auto_delete_keeps_what_it_must_and_deletes_what_is_due() {
    let world = World::new();
    let work = world.project("work");
    let boot = vendetta_ui_common::process::boot_id();
    let now = chrono::Utc::now().timestamp_millis();
    let master = vendetta_protocol_rt::master_directory();
    std::fs::create_dir_all(&master).unwrap();
    let sentinel = world.dir.path().join("gone-topic.jsonl");
    std::fs::write(&sentinel, "owned conversation sentinel\n").unwrap();
    // name: (project, stopped this long ago)
    let fixtures: &[(&str, &str, i64)] = &[
        ("gone-topic", "work", 4 * DAY),
        ("gone-plain", "work-two", 5 * DAY),
        ("recent", "work", DAY),
        ("kept", "work", 4 * DAY),
        ("coach", "coach", 4 * DAY),
        ("home", "home", 4 * DAY),
        ("exact", "work", 4 * DAY),
        ("reused", "work", 4 * DAY),
        ("master", vendetta_protocol::CHATS, 4 * DAY),
        ("manager", "work", 4 * DAY),
        ("blocked", "work", 4 * DAY),
        ("led", "work", 4 * DAY),
        ("asked", "work", 4 * DAY),
    ];
    let mut entries = HashMap::new();
    let mut process = HashMap::new();
    let mut key = HashMap::new();
    for (index, (name, project, age)) in fixtures.iter().enumerate() {
        let pid = 4_190_000 + index as u32;
        let cwd = if *name == "master" { &master } else { &work };
        let entry = json!({
            "boot": boot, "server": "", "pane": format!("%{}", 9000 + index),
            "tmux_session": "$90", "provider": "fixture", "pid": pid, "process_start": "100",
            "session_id": format!("auto-{name}"), "state": "idle", "detail": "Session ended",
            "activity": "stopped", "updated_ms": now - age, "title": format!("Auto {name}"),
            "project": project, "tab": "0: agents", "cwd": cwd,
            "session_file": if *name == "gone-topic" { sentinel.to_str().unwrap() } else { "" },
        });
        process.insert(
            *name,
            vendetta_protocol::process_key(boot, "fixture", pid, "100"),
        );
        key.insert(*name, conversation(&format!("auto-{name}")));
        entries.insert(*name, entry);
    }
    world.write(
        "history/fixture.json",
        &Value::Array(
            fixtures
                .iter()
                .map(|(name, ..)| entries[name].clone())
                .collect(),
        ),
    );
    // An earlier deletion of one never finished: auto-delete leaves it.
    world.write(
        "notifications/lifecycle/1-1-0.json",
        &json!({"id": "1-1-0", "entry": entries["blocked"], "conversation_key": key["blocked"],
                "process_key": process["blocked"], "topics": [], "state": "blocked"}),
    );
    // One schedule targets a session exactly; another reuses the one it started.
    let schedule = json!({"enabled": false, "provider": "fixture", "session_file": null,
                          "cwd": work, "tmux_session": "work", "prompt": "Check in"});
    let with = |extra: Value| {
        let mut schedule = schedule.clone();
        schedule
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        schedule
    };
    world.write(
        "schedules/state.json",
        &json!({"history": [], "records": [
            {"schedule": with(json!({"id": "exact-run", "session_id": "auto-exact"})),
             "created_minute": 0, "last_claimed_minute": null, "last_outcome": null},
            {"schedule": with(json!({"id": "reuse-run", "session_id": null, "reuse": true})),
             "created_minute": 0, "last_claimed_minute": null, "last_outcome": null,
             "conversation": {"provider": "fixture", "session_id": "auto-reused",
                              "conversation_key": key["reused"], "since_ms": now - 6 * DAY}},
        ]}),
    );
    let configure = |enabled: bool, note: &str| {
        world.configure(&format!(
            "[master.start]\n[auto_delete]\nenabled = {enabled}\nafter = \"72h\"\n\
             projects = [\"^work\", \"^coach\", \"^Chats$\"]\nskip_projects = [\"^coach$\"]\n# {note}\n"
        ));
    };
    configure(false, "");

    let shown = world.history();
    for (name, value) in &key {
        let entry = &shown[value];
        assert_eq!(entry["exited"], true, "{name}: {entry}");
        assert_eq!(entry["kept"], false, "{name}: {entry}");
        assert!(
            entry.get("deletes_ms").is_none(),
            "deletes_ms while off: {name}: {entry}"
        );
        assert_eq!(
            entry["master"].as_bool().unwrap_or(false),
            *name == "master",
            "{name}: {entry}"
        );
    }

    // The live agent leads `led`, with a stopped manager listed first.
    let lead_agent = world.spawn(&work, "auto-lead");
    let live = world.listed(&lead_agent).unwrap();
    assert_eq!(live["kept"], false, "{live}");
    let lead = conversation("auto-lead");
    world.write(
        "teams.json",
        &json!({"managers": {
            key["manager"].clone(): {"members": [key["recent"], key["led"]],
                                     "joined": {key["led"].clone(): 1}, "briefed": true},
            lead.clone(): {"members": [key["led"]], "joined": {key["led"].clone(): 2}, "briefed": true},
        }, "next": 2}),
    );
    assert_eq!(
        world.history()[&key["led"]]["managers"],
        json!([key["manager"], lead])
    );

    // Another is a member of a group whose keeper is away.
    world.write(
        "group-members.json",
        &json!({"members": [{"group": "g1", "no": 1, "keeper": "0011223344556677",
                             "place": {"kind": "own"}, "conversation": key["asked"]}]}),
    );

    // Keeping: by either key, refusing unknown keys and fields.
    let refused =
        |arguments: Value| format!("{:#}", world.call("keep_agents", arguments).unwrap_err());
    assert!(
        refused(json!({"agents": [conversation("nobody")], "kept": true}))
            .contains("Unknown agent")
    );
    assert!(refused(json!({"agents": [], "kept": true})).contains("at least one"));
    assert!(
        refused(json!({"agents": [key["kept"]], "kept": true, "pinned": true}))
            .contains("unknown field")
    );
    let kept = world
        .call(
            "keep_agents",
            json!({"agents": [process["kept"]], "kept": true}),
        )
        .unwrap();
    assert_eq!(kept, json!({"agents": [key["kept"]], "kept": true}));
    assert_eq!(world.history()[&key["kept"]]["kept"], true);
    assert_eq!(world.read("kept.json"), json!([key["kept"]]));
    // An agent may not keep, whatever it names.
    let refused = world
        .call_as(
            &lead_agent,
            "keep_agents",
            json!({"agents": [key["recent"]], "kept": true}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("Only the owner keeps"),
        "{refused:#}"
    );
    assert_eq!(world.history()[&key["recent"]]["kept"], false);

    // The dry run, while off: what a pass would delete, why the rest stay.
    let plan = world.call("auto_delete_plan", json!({})).unwrap();
    assert_eq!(plan["enabled"], false, "{plan}");
    assert_eq!(plan["after"], "72h", "{plan}");
    let deleted: std::collections::BTreeSet<_> = plan["delete"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["conversation_key"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        deleted,
        [key["gone-topic"].clone(), key["gone-plain"].clone()]
            .into_iter()
            .collect(),
        "{plan:#}"
    );
    let stay: HashMap<String, Value> = plan["stay"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["conversation_key"].as_str().unwrap().to_owned(),
                item.clone(),
            )
        })
        .collect();
    let expected = [
        ("recent", "recent"),
        ("kept", "kept"),
        ("coach", "skipped"),
        ("home", "not_included"),
        ("exact", "schedule"),
        ("reused", "schedule"),
        ("master", "master"),
        ("manager", "manager"),
        ("blocked", "requested"),
        ("led", "team"),
        ("asked", "group"),
    ];
    let reasons: HashMap<String, Value> = stay
        .iter()
        .map(|(key, item)| (key.clone(), item["reason"].clone()))
        .collect();
    assert_eq!(
        reasons,
        expected
            .iter()
            .map(|(name, reason)| (key[name].clone(), json!(reason)))
            .collect(),
        "{plan:#}"
    );
    assert_eq!(
        stay[&key["recent"]]["deletes_ms"],
        entries["recent"]["updated_ms"].as_i64().unwrap() + 72 * HOUR
    );
    let detail = |name: &str| stay[&key[name]]["detail"].as_str().unwrap().to_owned();
    assert!(detail("exact").contains("exact-run"), "{}", detail("exact"));
    assert!(
        detail("reused").contains("reuse-run"),
        "{}",
        detail("reused")
    );
    assert!(detail("coach").contains("^coach$"), "{}", detail("coach"));

    // The worker's pass, while off: nothing goes.
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Auto-delete", std::time::Duration::from_secs(600));
    let mut worker = world.worker();
    let pass = |worker: &mut Box<dyn vendetta_agents::agents::handle::Handle>| {
        vendetta_agents::agents::auto_delete::tick(worker.as_mut(), &heartbeat, true).unwrap()
    };
    assert!(pass(&mut worker).is_empty());
    let requests = || -> Vec<Value> {
        vendetta_agents::agents::lifecycle::list(&vendetta_agents::agents::lifecycle::directory())
            .unwrap()
            .iter()
            .filter(|request| request.id != "1-1-0")
            .map(|request| json!({"conversation_key": request.conversation_key, "state": request.state}))
            .collect()
    };
    assert!(requests().is_empty());
    assert!(
        key.values()
            .all(|value| world.history().contains_key(value))
    );

    // On: the due conversations go as a confirmed deletion does; files stay.
    configure(true, "");
    let mut gone = pass(&mut worker);
    gone.sort();
    let mut due = vec![key["gone-topic"].clone(), key["gone-plain"].clone()];
    due.sort();
    assert_eq!(gone, due);
    let survivors = world.history();
    for (name, _) in &expected {
        assert!(survivors.contains_key(&key[name]), "{name} deleted");
    }
    assert!(
        !survivors.contains_key(&key["gone-topic"]) && !survivors.contains_key(&key["gone-plain"])
    );
    assert_eq!(
        survivors[&key["recent"]]["deletes_ms"],
        entries["recent"]["updated_ms"].as_i64().unwrap() + 72 * HOUR
    );
    for name in [
        "kept", "coach", "home", "exact", "reused", "master", "manager", "blocked", "led", "asked",
    ] {
        assert!(survivors[&key[name]].get("deletes_ms").is_none(), "{name}");
    }
    let mut made = requests();
    made.sort_by_key(|request| request["conversation_key"].as_str().unwrap().to_owned());
    let mut want: Vec<Value> = due
        .iter()
        .map(|conversation| json!({"conversation_key": conversation, "state": "ready"}))
        .collect();
    want.sort_by_key(|request| request["conversation_key"].as_str().unwrap().to_owned());
    assert_eq!(made, want);
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "owned conversation sentinel\n"
    );
    let tombstones: std::collections::BTreeSet<String> = world
        .read("history/deleted.json")
        .as_array()
        .unwrap()
        .iter()
        .map(|stone| stone["session_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        tombstones,
        ["auto-gone-plain".to_owned(), "auto-gone-topic".to_owned()].into()
    );
    let after = world.call("auto_delete_plan", json!({})).unwrap();
    assert_eq!(after["enabled"], true);
    assert_eq!(after["delete"], json!([]), "{after:#}");

    // Unkept, a conversation goes in the next pass; so does the member once
    // its live manager stopped.
    let unkept = world
        .call(
            "keep_agents",
            json!({"agents": [key["kept"]], "kept": false}),
        )
        .unwrap();
    assert_eq!(unkept, json!({"agents": [key["kept"]], "kept": false}));
    assert_eq!(world.read("kept.json"), json!([]));
    lead_agent.kill();
    wait("the manager stops", || world.listed(&lead_agent).is_none());
    configure(true, "touched");
    let mut gone = pass(&mut worker);
    gone.sort();
    let mut due = vec![key["kept"].clone(), key["led"].clone()];
    due.sort();
    assert_eq!(gone, due);
    let left = world.history();
    assert!(left.contains_key(&key["recent"]) && left.contains_key(&key["coach"]));
    assert!(
        left.contains_key(&lead),
        "the manager, stopped just now, stays"
    );
}
