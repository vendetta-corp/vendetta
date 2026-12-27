//! Schedules and tasks.
use super::*;

#[test]
fn schedules_reach_the_scheduler_tools_once_and_lost_replies_stay_uncertain() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, params| match method {
        "scheduler_status" => Some(Ok(
            json!({"running":true,"schedules":[{"schedule":{"id":"daily"}}]}),
        )),
        "create_schedule" => Some(Err("Schedule ID already exists".into())),
        "run_schedule" => None,
        _ => Some(Ok(json!({"echo":params}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"schedule","request":"1","action":"list"}),
    );
    let listed = next_of(&mut socket, "schedule_result");
    assert_eq!(listed["request"], "1");
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["value"]["schedules"][0]["schedule"]["id"], "daily");

    let config = json!({"id":"daily","cron":"0 9 * * *","new":true,"cwd":"/w","tmux_session":"w","prompt":"Check"});
    write(
        &mut socket,
        json!({"type":"schedule","request":"2","action":"create","args":config}),
    );
    let failed = next_of(&mut socket, "schedule_result");
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["uncertain"], false);
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("already exists")
    );

    write(
        &mut socket,
        json!({"type":"schedule","request":"3","action":"run","args":{"id":"daily"}}),
    );
    let lost = next_of(&mut socket, "schedule_result");
    assert_eq!(lost["request"], "3");
    assert_eq!(lost["ok"], false);
    assert_eq!(lost["uncertain"], true, "{lost}");

    // A fresh connection serves the next call; the lost run is never resent.
    write(
        &mut socket,
        json!({"type":"schedule","request":"4","action":"enable","args":{"id":"daily","acknowledge_uncertain":true}}),
    );
    let enabled = next_of(&mut socket, "schedule_result");
    assert_eq!(enabled["ok"], true, "{enabled}");
    write(
        &mut socket,
        json!({"type":"schedule","request":"5","action":"stop"}),
    );
    let refused = next_of(&mut socket, "error");
    assert_eq!(refused["request"], "schedule");
    assert_eq!(refused["id"], "5", "a refusal names the request it settles");
    let calls = calls.lock().unwrap();
    let methods: Vec<&str> = calls.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "scheduler_status",
            "create_schedule",
            "run_schedule",
            "enable_schedule"
        ]
    );
    assert_eq!(calls[1].1, config);
    assert_eq!(
        calls[3].1,
        json!({"id":"daily","acknowledge_uncertain":true})
    );
}

/// Every other worker is asked for its runs, so the read has a connection of its
/// own: while one hangs, the app's other calls go on. Its answer then says whose
/// runs are missing.
#[test]
fn a_hung_workers_runs_hold_no_other_call_and_are_named_missing() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let (answer, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let (asked, reading) = std::sync::mpsc::channel();
    let asked = Mutex::new(asked);
    fake_control(socket_path.clone(), move |method, _| match method {
        "schedule_history" => {
            asked.lock().unwrap().send(()).unwrap();
            let _ = held.lock().unwrap().recv();
            Some(Ok(json!({
                "history": [],
                "unanswered": [{"id": "w2", "name": "mini", "why": "It did not answer in time.",
                                "asked": true}],
            })))
        }
        "scheduler_status" => Some(Ok(json!({"running": true, "schedules": []}))),
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"schedule","request":"runs","action":"history","args":{"id":"daily"}}),
    );
    reading.recv().unwrap();
    write(
        &mut socket,
        json!({"type":"schedule","request":"list","action":"list"}),
    );
    let listed = next_of(&mut socket, "schedule_result");
    assert_eq!(listed["request"], "list", "{listed}");
    answer.send(()).unwrap();
    let runs = next_of(&mut socket, "schedule_result");
    assert_eq!(runs["request"], "runs");
    assert_eq!(
        runs["value"],
        json!({"history": [], "missing": [
            "mini did not answer; the runs it keeps are missing. It did not answer in time."
        ]})
    );
}

#[test]
fn tasks_are_structured_with_hashes_and_edits_go_through_the_hub_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control-tasks.sock");
    let complete = Arc::new(AtomicBool::new(true));
    let vault_complete = complete.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| {
        match (method, params["method"].as_str()) {
            ("service_call", Some("projection")) => Some(Ok(json!({
            "complete": vault_complete.load(Ordering::Acquire), "timezone":"Europe/Athens", "as_of":"2026-10-24T20:00:00Z",
            "pending":[{"id":"c"}], "project_names":{},
            "tasks":[{"id":"task_a","hash":"h1","title":"Renew passport","status":"open","priority":"high",
                      "deadline":{"date":"2026-10-30","zone":"Europe/Athens"},"raw_text":"private capture",
                      "capture_source":{"chat":"x"},"mutation_id":"m0"}]}))),
            ("service_call", Some("task_mutate")) => {
                Some(Err("expected_hash does not match current task".into()))
            }
            _ => Some(Err("unexpected".into())),
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"tasks"}));
    let tasks = next_of(&mut socket, "tasks");
    assert_eq!(tasks["available"], true, "{tasks}");
    assert_eq!(tasks["pending"], 1);
    let task = &tasks["tasks"][0];
    assert_eq!(task["hash"], "h1");
    assert_eq!(task["deadline"]["date"], "2026-10-30");
    for private in ["raw_text", "capture_source", "mutation_id"] {
        assert!(task.get(private).is_none(), "{private} leaked");
    }

    let change = json!({"id":"task_a","expected_hash":"stale","mutation_id":"app-1","patch":{"status":"done"}});
    write(
        &mut socket,
        json!({"type":"task","request":"t1","action":"mutate","args":change}),
    );
    let conflict = next_of(&mut socket, "task_result");
    assert_eq!(conflict["ok"], false);
    assert_eq!(conflict["uncertain"], false);
    assert!(
        conflict["message"]
            .as_str()
            .unwrap()
            .contains("expected_hash")
    );
    // The connection's own calls (its `subscribe`) may come in between.
    let mutate = (
        "service_call".to_owned(),
        json!({"service": "tasks", "method": "task_mutate", "args": change}),
    );
    assert!(
        calls.lock().unwrap().contains(&mutate),
        "{:?}",
        calls.lock().unwrap()
    );

    complete.store(false, Ordering::Release);
    write(&mut socket, json!({"type":"tasks"}));
    let partial = next_of(&mut socket, "tasks");
    assert_eq!(
        partial["available"], false,
        "an unreadable vault is not a short list"
    );
}

#[test]
fn schedule_runs_link_to_the_chat_they_started() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    fake_control(socket_path.clone(), |_, _| {
        Some(Ok(json!({"history":[
            {"id":"daily","occurrence":"minute:1","status":"succeeded","started_ms":1,
             "receipt":{"conversation_key":"conv-a"}},
            {"id":"daily","occurrence":"minute:2","status":"succeeded","started_ms":2,
             "receipt":{"conversation_key":"conv-unknown"}}
        ]})))
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("dot", "dot").unwrap();
    let thread = app
        .create("✓ dot / health", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[
            {"conversation_key":"conv-a","destination":{"channel":"app","thread":thread}},
            {"conversation_key":"conv-gone","deleted":true,"destination":{"channel":"app","thread":"t-old"}}
        ]})
        .to_string(),
    )
    .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"schedule","request":"h","action":"history","args":{"id":"daily"}}),
    );
    let reply = next_of(&mut socket, "schedule_result");
    let runs = reply["value"]["history"].as_array().unwrap();
    assert_eq!(runs[0]["topic"], thread);
    assert!(runs[1].get("topic").is_none());
}
