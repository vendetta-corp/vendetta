//! Ephemeral conversations through the worker, auto-delete off (once
//! `tests/ephemeral.py`): marking and its refusals, keeping and ephemeral
//! clearing each other, the listings' dates, `create_agent {ephemeral}`, and
//! the minute check deleting a stopped one and stopping then deleting an idle
//! live one, while a busy one and the rest stay.

use super::tests::wait_for_pid;
use super::*;

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;

fn conversation(session: &str) -> String {
    vendetta_protocol::conversation_key("", "fixture", 0, "", session)
}

#[test]
fn ephemeral_conversations_go_once_idle_and_nothing_else_does() {
    let world = World::with_tmux();
    world.configure("[master.start]\n[auto_delete]\nenabled = false\nephemeral_after = \"1m\"\n");
    let work = world.project("work");
    let boot = vendetta_ui_common::process::boot_id();
    let now = chrono::Utc::now().timestamp_millis();
    let master = vendetta_protocol::master_directory();
    std::fs::create_dir_all(&master).unwrap();
    let names = ["stale", "toggled", "plain", "master"];
    let mut entries = Vec::new();
    let mut key = std::collections::HashMap::new();
    let mut process = std::collections::HashMap::new();
    for (index, name) in names.iter().enumerate() {
        let pid = 4_290_000 + index as u32;
        let (project, cwd) = if *name == "master" {
            (vendetta_protocol::CHATS, &master)
        } else {
            ("home", &work)
        };
        entries.push(json!({
            "boot": boot, "server": "", "pane": format!("%{}", 9100 + index), "tmux_session": "$91",
            "provider": "fixture", "pid": pid, "process_start": "100",
            "session_id": format!("eph-{name}"), "state": "idle", "detail": "Session ended",
            "activity": "stopped", "updated_ms": now - 2 * HOUR, "title": format!("Eph {name}"),
            "project": project, "tab": "0: agents", "session_file": "", "cwd": cwd,
        }));
        key.insert(*name, conversation(&format!("eph-{name}")));
        process.insert(
            *name,
            vendetta_protocol::process_key(boot, "fixture", pid, "100"),
        );
    }
    world.write("history/fixture.json", &Value::Array(entries));

    let shown = world.history();
    for name in names {
        assert_eq!(shown[&key[name]]["ephemeral"], false, "{name}");
    }
    let options = world.call("launch_options", json!({})).unwrap();
    assert_eq!(options["ephemeral_after_ms"], MINUTE, "{options}");

    // Marking: by either key; refused for unknown keys, fields, and the Master.
    let refused = |arguments: Value| {
        format!(
            "{:#}",
            world.call("ephemeral_agents", arguments).unwrap_err()
        )
    };
    assert!(
        refused(json!({"agents": [conversation("nobody")], "ephemeral": true}))
            .contains("Unknown agent")
    );
    assert!(
        refused(json!({"agents": [key["master"]], "ephemeral": true})).contains("never ephemeral")
    );
    assert!(
        refused(json!({"agents": [key["stale"]], "ephemeral": true, "soon": true}))
            .contains("unknown field")
    );
    let marked = world
        .call(
            "ephemeral_agents",
            json!({"agents": [process["stale"]], "ephemeral": true}),
        )
        .unwrap();
    assert_eq!(marked, json!({"agents": [key["stale"]], "ephemeral": true}));
    let stale = &world.history()[&key["stale"]];
    assert_eq!(stale["ephemeral"], true);
    assert_eq!(
        stale["deletes_ms"],
        stale["updated_ms"].as_i64().unwrap() + MINUTE
    );
    // Keeping and ephemeral clear each other.
    world
        .call(
            "keep_agents",
            json!({"agents": [key["toggled"]], "kept": true}),
        )
        .unwrap();
    world
        .call(
            "ephemeral_agents",
            json!({"agents": [key["toggled"]], "ephemeral": true}),
        )
        .unwrap();
    let toggled = &world.history()[&key["toggled"]];
    assert_eq!(
        (&toggled["ephemeral"], &toggled["kept"]),
        (&json!(true), &json!(false))
    );
    world
        .call(
            "keep_agents",
            json!({"agents": [key["toggled"]], "kept": true}),
        )
        .unwrap();
    let toggled = &world.history()[&key["toggled"]];
    assert_eq!(
        (&toggled["ephemeral"], &toggled["kept"]),
        (&json!(false), &json!(true))
    );
    assert!(toggled.get("deletes_ms").is_none(), "{toggled}");
    assert_eq!(world.read("ephemeral.json"), json!([key["stale"]]));
    let plan = world.call("auto_delete_plan", json!({})).unwrap();
    assert_eq!(plan["enabled"], false);
    assert_eq!(plan["ephemeral_after"], "1m");
    let due: Vec<_> = plan["delete"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["conversation_key"])
        .collect();
    assert_eq!(due, [&json!(key["stale"])], "{plan:#}");

    // New agents: ephemeral from their start, or not; never the Master or a window.
    let create = |ephemeral: Option<bool>| {
        let mut arguments = json!({"provider": "fixture", "cwd": work, "project": "work"});
        if let Some(ephemeral) = ephemeral {
            arguments["ephemeral"] = json!(ephemeral);
        }
        world.call("create_agent", arguments).unwrap()
    };
    let fleeting = create(Some(true));
    assert_eq!(fleeting["ephemeral"], true, "{fleeting}");
    let busy = create(Some(true));
    let lasting = create(None);
    assert_eq!(lasting["ephemeral"], false, "{lasting}");
    let refused = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": master, "project": vendetta_protocol::CHATS, "ephemeral": true}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("Master is never"),
        "{refused:#}"
    );
    let refused = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "placement": "terminal", "ephemeral": true}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("not a terminal window"),
        "{refused:#}"
    );
    let fleeting = world.agent_at(wait_for_pid(&world, &fleeting));
    let busy = world.agent_at(wait_for_pid(&world, &busy));
    let lasting = world.agent_at(wait_for_pid(&world, &lasting));
    let fleeting_key = conversation(&fleeting.session);
    let busy_key = conversation(&busy.session);
    assert_eq!(world.listed(&fleeting).unwrap()["ephemeral"], true);
    let listed = world.listed(&lasting).unwrap();
    assert_eq!(listed["ephemeral"], false);
    assert!(listed.get("deletes_ms").is_none(), "{listed}");
    // The process key followed its conversation once named.
    wait("the ephemeral process key follows its conversation", || {
        world
            .read("ephemeral.json")
            .as_array()
            .unwrap()
            .contains(&json!(fleeting_key))
    });
    let live = world.listed(&fleeting).unwrap();
    assert_eq!(
        live["deletes_ms"],
        live["updated_ms"].as_i64().unwrap() + MINUTE,
        "{live}"
    );

    // An agent may not make one ephemeral.
    let refused = world
        .call_as(
            &lasting,
            "ephemeral_agents",
            json!({"agents": [key["plain"]], "ephemeral": true}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("Only the owner makes conversations ephemeral"),
        "{refused:#}"
    );
    assert_eq!(world.history()[&key["plain"]]["ephemeral"], false);

    // Backdated: the idle one is due, the busy one works.
    let old = chrono::Utc::now().timestamp_millis() - 5 * MINUTE;
    world.status(&fleeting, json!({"updated_ms": old}));
    world.status(&busy, json!({"state": "running", "updated_ms": old}));
    world.status(&lasting, json!({"updated_ms": old}));
    let busy_listed = world.listed(&busy).unwrap();
    assert_eq!(busy_listed["state"], "running");
    assert!(busy_listed.get("deletes_ms").is_none(), "{busy_listed}");
    let heartbeat =
        vendetta_protocol::Heartbeat::new("Auto-delete", std::time::Duration::from_secs(600));
    let mut worker = world.worker();
    let mut deleted = Vec::new();
    wait("the ephemeral conversations go", || {
        deleted.extend(
            vendetta_agents::agents::auto_delete::tick(worker.as_mut(), &heartbeat, false).unwrap(),
        );
        let history = world.history();
        !history.contains_key(&key["stale"])
            && !fleeting.alive()
            && !history.contains_key(&fleeting_key)
    });
    deleted.sort();
    let mut want = vec![key["stale"].clone(), fleeting_key.clone()];
    want.sort();
    assert_eq!(deleted, want);
    assert!(busy.alive() && world.listed(&busy).is_some());
    assert!(lasting.alive());
    let history = world.history();
    for name in ["toggled", "plain", "master"] {
        assert!(history.contains_key(&key[name]), "{name}");
    }
    let mut requested: Vec<String> =
        vendetta_agents::agents::lifecycle::list(&vendetta_agents::agents::lifecycle::directory())
            .unwrap()
            .into_iter()
            .map(|request| request.conversation_key)
            .collect();
    requested.sort();
    assert_eq!(requested, want);
    assert_eq!(world.read("ephemeral.json"), json!([busy_key]));
}
