//! The Personal Hub's tasks in the Master's chat: projections, pagination, reminders, and their receipts.

use super::*;
use crate::router::running::UNSENT_REST;

#[test]
fn personal_projection_is_complete_sorted_and_never_an_empty_error() {
    let mut snapshot = hub_snapshot("g1", 600);
    snapshot["tasks"].as_array_mut().unwrap().reverse();
    snapshot["tasks"].as_array_mut().unwrap().push(
            json!({"id":"finished","title":"Completed secret","status":"done","priority":"normal","project_ids":[]}));
    let projection = personal_projection(Ok(snapshot));
    assert_eq!(projection.text.matches("Private task ").count(), 600);
    assert!(
        projection.text.find("Private task 0:").unwrap()
            < projection.text.find("Private task 599:").unwrap()
    );
    assert!(!projection.text.contains("Completed secret"));
    for mut invalid in [
        json!({"generation":"g","complete":false,"errors":[],"tasks":[]}),
        json!({"generation":"g","complete":true,"errors":["unreadable"],"tasks":[]}),
        json!({"generation":"g","complete":true,"errors":[]}),
        json!({"generation":"g","complete":true,"errors":[],"tasks":[{"id":"a"}]}),
    ] {
        invalid["timezone"] = json!("Europe/Athens");
        invalid["as_of"] = json!("2026-10-01T12:00:00Z");
        let projection = personal_projection(Ok(invalid));
        assert!(projection.text.contains("unavailable"));
    }
    assert!(
        personal_projection(Err(anyhow::anyhow!("private path")))
            .text
            .contains("unavailable")
    );
    assert!(
        !personal_projection(Err(anyhow::anyhow!("private path")))
            .text
            .contains("private path")
    );
    let empty = personal_projection(Ok(hub_snapshot("empty", 0))).text;
    assert!(!empty.contains("unavailable"));
    assert!(!empty.contains("\n- "));
}

#[test]
fn personal_projection_sparse_tasks_hide_sandbox_data_and_descriptions() {
    let mut snapshot = hub_snapshot("hidden-generation", 0);
    snapshot["tasks"] = json!([
        {"id":"hidden-task-a","title":"  Buy\ncoffee  ","status":"open",
         "description":"Hidden full description","raw_text":"Hidden raw capture"},
        {"id":"hidden-task-b","title":"Book a checkup","status":"pending",
         "priority":null,"project_ids":null,"deadline":null,"scheduled":null,
         "snoozed_until":"","next_reminder":null},
        {"id":"hidden-task-c","title":"Pick up parcel","status":"open",
         "priority":"normal","project_ids":[]}
    ]);
    let text = personal_projection(Ok(snapshot)).text;
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("- "))
            .collect::<Vec<_>>(),
        ["- Buy coffee", "- Book a checkup", "- Pick up parcel"]
    );
    assert_eq!(
        text.lines().count(),
        4,
        "Sparse tasks need no metadata rows"
    );
    for hidden in [
        "hidden-",
        "Europe/",
        "snapshot",
        "normal",
        "none",
        "null",
        "Hidden full",
        "Hidden raw",
        "Due ",
        "Starts ",
        "Snoozed",
        "Remind",
        "Priority",
        "Projects",
    ] {
        assert!(!text.contains(hidden), "Leaked {hidden}");
    }
}

#[test]
fn personal_projection_preserves_dates_priorities_and_actionable_order() {
    let mut snapshot = hub_snapshot("temporal", 6);
    snapshot["project_names"] = json!({"project-home-uuid":"Home", "project-health-uuid":"Health"});
    let tasks = snapshot["tasks"].as_array_mut().unwrap();
    tasks[0]["priority"] = json!("low");
    tasks[0]["created_at"] = json!("2020-01-01T00:00:00Z");
    tasks[1]["deadline"] = json!({"instant":"2026-10-01T11:59:00Z",
            "local":"2026-10-01T14:59:00+03:00","zone":"Europe/Athens"});
    tasks[1]["priority"] = json!("low");
    tasks[2]["deadline"] = json!({"date":"2026-10-01","zone":"America/Los_Angeles",
            "sort_instant":"2026-10-02T06:59:00Z"});
    tasks[2]["project_ids"] = json!(["project-home-uuid", "project-health-uuid"]);
    tasks[2]["snoozed_until"] = json!("2026-10-01T13:00:00Z");
    tasks[2]["next_reminder"] = json!("2026-10-01T14:00:00Z");
    tasks[3]["scheduled"] = json!({"instant":"2026-10-01T12:30:00Z",
            "local":"2026-10-01T15:30:00+03:00","zone":"Europe/Athens"});
    tasks[4]["priority"] = json!("high");
    tasks[4]["created_at"] = json!("2021-01-01T00:00:00Z");
    tasks[5]["priority"] = json!("high");
    tasks[5]["created_at"] = json!("2020-01-01T00:00:00Z");
    let text = personal_projection(Ok(snapshot.clone())).text;
    let positions: Vec<_> = [1, 3, 2, 5, 4, 0]
        .into_iter()
        .map(|id| text.find(&format!("Private task {id}:")).unwrap())
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(text.matches("Due ").count(), 2);
    assert_eq!(text.matches("Starts ").count(), 1);
    assert!(text.contains("Due 1 Oct, 14:59"));
    assert!(text.contains("Starts 1 Oct, 15:30"));
    assert!(text.contains("Due 1 Oct · Snoozed until 1 Oct, 16:00 · Remind 1 Oct, 17:00"));
    assert!(text.contains("Home · Health"));
    assert_eq!(text.matches("Priority: high").count(), 2);
    assert_eq!(text.matches("overdue").count(), 1);
    assert!(!text.contains("task-"));
    assert!(!text.contains("uuid"));
    assert!(!text.contains("Europe/"));
    assert!(!text.contains("America/"));
    snapshot["as_of"] = json!("2026-10-02T06:58:59Z");
    assert_eq!(
        personal_projection(Ok(snapshot.clone()))
            .text
            .matches("overdue")
            .count(),
        1
    );
    snapshot["as_of"] = json!("2026-10-02T07:00:00Z");
    assert_eq!(
        personal_projection(Ok(snapshot.clone()))
            .text
            .matches("overdue")
            .count(),
        2
    );
    snapshot["tasks"][2]["deadline"]["sort_instant"] = Value::Null;
    let invalid = personal_projection(Ok(snapshot)).text;
    assert!(invalid.contains("unavailable"));
    assert!(!invalid.contains("Private task"));
}

#[test]
fn personal_projection_uses_date_specific_offsets_and_keeps_calendar_dates() {
    let mut snapshot = hub_snapshot("seasonal", 1);
    snapshot["tasks"][0]["deadline"] = json!({"date":"2027-01-02","zone":"America/Los_Angeles",
            "sort_instant":"2027-01-03T07:59:00Z"});
    snapshot["tasks"][0]["scheduled"] = json!({"instant":"2027-01-02T10:00:00Z",
            "local":"2027-01-02T02:00:00-08:00","zone":"America/Los_Angeles"});
    snapshot["tasks"][0]["snoozed_until"] = json!("2026-07-02T10:00:00Z");
    snapshot["tasks"][0]["next_reminder"] = json!("2026-12-02T10:00:00Z");
    let text = personal_projection(Ok(snapshot)).text;
    assert!(text.contains("Due 2 Jan 2027"));
    assert!(text.contains("Starts 2 Jan 2027, 12:00"));
    assert!(text.contains("Snoozed until 2 Jul, 13:00"));
    assert!(text.contains("Remind 2 Dec, 12:00"));
    assert!(!text.contains("Due 3 Jan"));
}

#[test]
fn personal_projection_names_projects_once_without_exposing_unresolved_ids() {
    let mut snapshot = hub_snapshot("names", 3);
    snapshot["project_names"] = json!({"p-a":"Home", "p-b":"Home", "p-c":"Garden"});
    snapshot["tasks"][0]["title"] = json!("Home: Fix the tap");
    snapshot["tasks"][0]["project_ids"] = json!(["p-a", "p-b", "p-c"]);
    snapshot["tasks"][1]["title"] = json!("[Home] Buy paint");
    snapshot["tasks"][1]["project_ids"] = json!(["p-a"]);
    snapshot["tasks"][2]["project_ids"] = json!(["missing-uuid"]);
    let text = personal_projection(Ok(snapshot.clone())).text;
    assert_eq!(
        text.matches("Home").count(),
        2,
        "Do not duplicate project title prefixes"
    );
    assert_eq!(text.matches("Garden").count(), 1);
    assert_eq!(text.matches("\n- ").count(), 3);
    assert!(text.contains("unavailable"));
    assert!(!text.contains("missing-uuid"));
    assert!(!text.contains("p-a"));
    snapshot["project_names"] = json!({});
    snapshot["presentation_warnings"] = json!(["private/path/must-not-leak"]);
    let text = personal_projection(Ok(snapshot)).text;
    assert!(!text.contains("private/path"));
    assert_eq!(text.matches("\n- ").count(), 3);
}

#[test]
fn personal_final_pagination_keeps_one_generation_across_drain_ticks() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("original", 600).to_string(),
    )
    .unwrap();
    harness.lock().paginate_plain = true;
    harness.lock().sent.clear();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Answer")], false),
    );
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(!router.drain(0, &agent).unwrap());
    let mut replacement = hub_snapshot("replacement", 1);
    replacement["tasks"][0]["title"] = json!("Replacement task");
    fs::write(
        directory.path().join("snapshot.json"),
        replacement.to_string(),
    )
    .unwrap();
    while !router.drain(0, &agent).unwrap() {}
    let text: String = harness
        .lock()
        .sent
        .iter()
        .map(|part| part["text"].as_str().unwrap())
        .collect();
    assert_eq!(text.matches("Private task ").count(), 600);
    for index in 0..600 {
        assert_eq!(text.matches(&format!("Private task {index}:")).count(), 1);
    }
    assert!(!text.contains("Replacement task"));
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("Private task"));
}

#[test]
fn personal_notices_and_question_prompts_are_scoped_and_fail_honestly() {
    for telegram in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        enable_hub(&directory, &harness, &mut router);
        fs::write(
            directory.path().join("snapshot.json"),
            hub_snapshot("notice", 2).to_string(),
        )
        .unwrap();
        // Legacy checkpoints lack project; display names are not identity.
        router.state.topics[0].project.clear();
        router.state.topics[0].name = "Renamed by owner".into();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().sent.clear();
        router.notice(&destination, "Notice").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("Private task"), telegram);
        harness.lock().sent.clear();
        router.request_reply(&destination, "Question").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("Private task"), telegram);
        assert_eq!(harness.lock().sent.last().unwrap()["text"], "Question");
        harness.lock().sent.clear();
        router
            .notice(
                &super::super::tests::destination(Some("unrelated")),
                "Other",
            )
            .unwrap();
        assert!(
            !harness
                .lock()
                .sent
                .iter()
                .any(|part| part["text"].as_str().unwrap().contains("Private task"))
        );
        fs::write(directory.path().join("snapshot.json"), "invalid JSON").unwrap();
        harness.lock().sent.clear();
        router.notice(&destination, "Source error").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("unavailable"), telegram);
        assert!(!text.contains("Private task"));
    }
}

#[test]
fn personal_projection_requires_the_current_unique_master_not_a_topic_name() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("scope", 1).to_string(),
    )
    .unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.state.topics[0].project.clear();
    assert!(router.personal_destination(&destination));
    // A chat in Chats, its topic named "Master", is not the Master.
    harness.lock().agents[0]["master"] = json!(false);
    router.state.topics[0].name = "Master".into();
    router.discover().unwrap();
    harness.lock().sent.clear();
    router.notice(&destination, "Worker notice").unwrap();
    assert!(
        !harness
            .lock()
            .sent
            .iter()
            .any(|part| part["text"].as_str().unwrap().contains("Private task"))
    );
    harness.lock().agents[0]["master"] = json!(true);
    let mut duplicate = agent("idle");
    make_master(&mut duplicate);
    duplicate["id"] = json!("second");
    duplicate["conversation_key"] = json!("other-conversation");
    duplicate["process_key"] = json!("other-process");
    duplicate["session_id"] = json!("other-session");
    harness.lock().agents.push(duplicate);
    router.discover().unwrap();
    assert!(!router.personal_destination(&destination));
}

#[test]
fn personal_reminder_markers_require_an_explicit_leading_correlation() {
    assert_eq!(
        reminder_marker("[vendetta-schedule abc-123]\nReminder"),
        Some(("abc-123", "Reminder"))
    );
    assert_eq!(reminder_marker("Quoted [vendetta-schedule abc-123]"), None);
    assert_eq!(reminder_marker("[vendetta-schedule ]\nReminder"), None);
    assert_eq!(
        reminder_marker("[vendetta-schedule abc 123]\nReminder"),
        None
    );
    let echo = "[vendetta-schedule abc-123]\nReminder";
    assert_eq!(strip_reminder_marker(echo, None), echo);
    assert_eq!(strip_reminder_marker(echo, Some("other")), echo);
    assert_eq!(strip_reminder_marker(echo, Some("abc-123")), "Reminder");
}

#[test]
fn personal_assistant_marker_without_input_association_does_not_suppress_output() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("echo", 1).to_string(),
    )
    .unwrap();
    let echo = "[vendetta-schedule not-owned]\nOrdinary response quoting a marker.";
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", echo)], false),
    );
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).unwrap());
    assert!(harness.lock().sent.iter().any(|part| part["text"] == echo));
}

#[test]
fn schedule_runs_ask_the_plugin_whose_name_prefixes_them() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("runs", 1).to_string(),
    )
    .unwrap();
    {
        let mut harness = harness.lock();
        harness.services = vec![json!({"name": "hub-runs", "plugin": "hub",
            "methods": [{"name": "run_status"}, {"name": "run_receipt"}]})];
        harness
            .runs
            .insert("hub-said".into(), ("submitted".into(), true));
        harness
            .runs
            .insert("hub-stale".into(), ("submitted".into(), false));
        let mut finished = batch("finished", &[], false);
        finished["messages"] = json!([
            {"id": "said", "text": "Call the bank", "schedule_run": "hub-said"},
            {"id": "stale", "text": "Already done", "schedule_run": "hub-stale"},
            {"id": "other", "text": "Nobody tracks this", "schedule_run": "elsewhere-1"},
        ]);
        harness.batches.insert(Some("baseline".into()), finished);
    }
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).unwrap());
    let harness = harness.lock();
    let texts: Vec<_> = harness
        .sent
        .iter()
        .map(|part| part["text"].clone())
        .collect();
    assert!(texts.contains(&json!("Call the bank")), "{texts:?}");
    assert!(texts.contains(&json!("Nobody tracks this")), "{texts:?}");
    assert!(!texts.contains(&json!("Already done")), "{texts:?}");
    // The run the plugin no longer wants said is acknowledged as suppressed.
    assert_eq!(harness.runs["hub-stale"].0, "suppressed");
    assert!(
        harness
            .calls
            .iter()
            .all(|(name, args)| name != "service_call"
                || args["service"] == "hub-runs"
                || args["method"] == "projection")
    );
}

#[test]
fn personal_progress_is_not_capped_and_errors_replace_the_old_projection() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    let mut snapshot = hub_snapshot("progress", 600);
    for task in snapshot["tasks"].as_array_mut().unwrap() {
        task["title"] = json!(format!(
            "{} {}",
            task["title"].as_str().unwrap(),
            "z".repeat(2000)
        ));
    }
    fs::write(directory.path().join("snapshot.json"), snapshot.to_string()).unwrap();
    harness.lock().paginate_plain = true;
    harness.lock().sent.clear();
    commentary(&harness, "personal-turn", "Commentary");
    let agent: Agent = serde_json::from_value(agent("running")).unwrap();
    router.sync_running(0, &agent, true).unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(running.additional_message_ids.len() > 256);
    let text: String = harness
        .lock()
        .sent
        .iter()
        .map(|part| part["text"].as_str().unwrap())
        .collect();
    assert_eq!(text.matches("Private task ").count(), 600);
    fs::write(directory.path().join("snapshot.json"), "broken").unwrap();
    allow_progress_edit(&mut router);
    router.sync_running(0, &agent, true).unwrap();
    let edits = &harness.lock().edits;
    assert!(edits[0].2["text"].as_str().unwrap().contains("unavailable"));
    assert!(
        edits
            .iter()
            .all(|edit| !edit.2["text"].as_str().unwrap().contains("Private task"))
    );
}

#[test]
fn personal_final_uncertainty_preserves_receipts_and_never_replays() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("failure", 600).to_string(),
    )
    .unwrap();
    {
        let mut harness = harness.lock();
        harness.paginate_plain = true;
        harness.fail_send_at = Some(harness.send_attempts + 2);
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", "Answer")], false),
        );
    }
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 1, .. })
    ));
    let attempts = harness.lock().send_attempts;
    harness.lock().fail_send_at = None;
    assert!(router.drain(0, &agent).is_err());
    assert_eq!(harness.lock().send_attempts, attempts);
}

/// The Master's chat's replies and task lists sent so far, in order.
fn told(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    let texts = sent_texts(harness).into_iter();
    texts
        .filter_map(|text| {
            if text.contains("Private task") {
                Some("tasks".to_owned())
            } else if text.contains("unavailable") {
                Some("no tasks".to_owned())
            } else {
                ["first", "second", "changed", "NEXT REPLY", UNSENT_REST]
                    .contains(&text.as_str())
                    .then_some(text)
            }
        })
        .collect()
}

/// The Master's chat, about to be sent a reply of two parts and a task list, then another.
fn master_replies() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    list_tasks(&directory, 2);
    let mut h = harness.lock();
    h.sent.clear();
    h.batches.insert(
        Some("baseline".into()),
        batch(
            "finished",
            &[("reply", "first|second"), ("later", "NEXT REPLY")],
            false,
        ),
    );
    drop(h);
    (directory, harness, router)
}

fn list_tasks(directory: &TempDir, count: usize) {
    let snapshot = hub_snapshot("tasks", count).to_string();
    fs::write(directory.path().join("snapshot.json"), snapshot).unwrap();
}

/// The next run, its tasks as `snapshot.json` has them.
fn next_run(directory: &TempDir, harness: &Arc<Mutex<Harness>>, router: Router) -> Router {
    drop(router);
    harness.lock().stop_after_send = None;
    let mut resumed = reopen(directory, harness);
    harness.lock().services.clear();
    enable_hub(directory, harness, &mut resumed);
    resumed
}

/// A reply cut after `sent` parts, before a send or `between` two, is finished by the next run.
fn cut_reply_is_finished(sent: usize, between: bool) {
    for changed in [false, true] {
        let (directory, harness, mut router) = master_replies();
        {
            let mut h = harness.lock();
            if between {
                h.stop_after_send = Some(router.stop.clone());
            } else {
                let attempt = h.send_attempts + 1 + sent;
                h.refuse_send_at = Some((attempt, Some(Duration::ZERO)));
            }
        }
        assert_eq!(router.tick().is_err(), between);
        assert!(router.state.topics[0].pending.is_none());
        assert_eq!(told(&harness), ["first", "second"][..sent]);
        if changed {
            fs::write(directory.path().join("snapshot.json"), "not up yet").unwrap();
        }
        let mut resumed = next_run(&directory, &harness, router);
        for _ in 0..3 {
            resumed.tick().unwrap();
        }
        let tasks = if changed { "no tasks" } else { "tasks" };
        assert_eq!(
            told(&harness),
            ["first", "second", tasks, "NEXT REPLY", tasks],
            "{sent} sent, between two: {between}, tasks changed: {changed}"
        );
    }
}

#[test]
fn a_reply_a_stop_cut_is_finished_though_the_tasks_it_lists_changed() {
    cut_reply_is_finished(1, false);
}

#[test]
fn a_reply_a_stop_cut_before_its_task_list_is_finished_with_the_list_of_now() {
    cut_reply_is_finished(2, false);
}

#[test]
fn a_reply_a_stop_left_unsent_is_sent_though_the_tasks_it_lists_changed() {
    cut_reply_is_finished(0, false);
}

#[test]
fn a_reply_a_stop_cut_between_two_parts_is_finished_though_the_tasks_it_lists_changed() {
    cut_reply_is_finished(1, true);
}

/// A reply cut within its task list goes on in the same list, and leaves out the rest of another.
fn reply_cut_within_its_list(changed: bool) {
    let (directory, harness, mut router) = master_replies();
    list_tasks(&directory, 300);
    harness.lock().paginate_plain = true;
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(!router.drain(0, &agent).unwrap());
    let before = told(&harness);
    assert!(before.iter().any(|text| text == "tasks"), "{before:?}");
    if changed {
        fs::write(directory.path().join("snapshot.json"), "not up yet").unwrap();
    }
    let mut resumed = next_run(&directory, &harness, router);
    while !resumed.drain(0, &agent).unwrap() {}
    let texts = sent_texts(&harness);
    let next = texts.iter().position(|text| text == "NEXT REPLY").unwrap();
    if changed {
        assert_eq!(told(&harness)[before.len()..], ["NEXT REPLY", "no tasks"]);
    } else {
        let first: String = texts[..next].concat();
        for index in 0..300 {
            assert_eq!(first.matches(&format!("Private task {index}:")).count(), 1);
        }
    }
}

#[test]
fn a_reply_cut_within_its_task_list_goes_on_in_the_same_list() {
    reply_cut_within_its_list(false);
}

#[test]
fn a_reply_cut_within_a_task_list_that_changed_leaves_out_its_rest() {
    reply_cut_within_its_list(true);
}

/// A reply cut after `sent` parts, `parts` as the next run finds it: what the chat gets in all.
fn reply_found_changed(sent: usize, parts: &str) -> Vec<String> {
    let (directory, harness, mut router) = master_replies();
    {
        let mut h = harness.lock();
        let attempt = h.send_attempts + 1 + sent;
        h.refuse_send_at = Some((attempt, Some(Duration::ZERO)));
    }
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "finished",
            &[("reply", parts), ("later", "NEXT REPLY")],
            false,
        ),
    );
    let mut resumed = next_run(&directory, &harness, router);
    for _ in 0..3 {
        resumed.tick().unwrap();
    }
    told(&harness)
}

#[test]
fn a_cut_reply_goes_on_as_it_is_now_if_what_was_sent_is_unchanged() {
    let whole = ["first", "changed", "tasks", "NEXT REPLY", "tasks"];
    assert_eq!(reply_found_changed(0, "first|changed"), whole);
    assert_eq!(reply_found_changed(1, "first|changed"), whole);
}

#[test]
fn a_cut_reply_whose_sent_part_changed_is_given_up_and_the_chat_told() {
    assert_eq!(
        reply_found_changed(1, "changed|second"),
        ["first", UNSENT_REST, "NEXT REPLY", "tasks"]
    );
}

#[test]
fn a_cut_reply_saved_without_what_was_sent_is_given_up_and_the_chat_told() {
    let (directory, harness, mut router) = master_replies();
    {
        let mut h = harness.lock();
        h.refuse_send_at = Some((h.send_attempts + 2, Some(Duration::ZERO)));
    }
    router.tick().unwrap();
    // A checksum of the whole reply with its linked files' ids, as an earlier version saved.
    router.state.topics[0].progress[0].fingerprint =
        format!("{}+{}", "a".repeat(16), "b".repeat(64));
    router.persist().unwrap();
    let mut resumed = next_run(&directory, &harness, router);
    for _ in 0..3 {
        resumed.tick().unwrap();
    }
    assert_eq!(
        told(&harness),
        ["first", UNSENT_REST, "NEXT REPLY", "tasks"]
    );
}

#[test]
fn a_stop_before_the_line_that_a_reply_was_given_up_leaves_it_to_the_next_run() {
    let (directory, harness, mut router) = master_replies();
    let refuse = |after: usize| {
        let mut h = harness.lock();
        h.refuse_send_at = Some((h.send_attempts + 1 + after, Some(Duration::ZERO)));
    };
    refuse(1);
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "finished",
            &[("reply", "changed|second"), ("later", "NEXT REPLY")],
            false,
        ),
    );
    let mut router = next_run(&directory, &harness, router);
    refuse(0);
    router.tick().unwrap();
    assert_eq!(told(&harness), ["first"]);
    let mut resumed = next_run(&directory, &harness, router);
    for _ in 0..3 {
        resumed.tick().unwrap();
    }
    assert_eq!(
        told(&harness),
        ["first", UNSENT_REST, "NEXT REPLY", "tasks"]
    );
}

#[test]
fn a_stop_after_a_reminder_no_longer_wanted_keeps_the_chat() {
    let (directory, harness, mut router) = master_replies();
    {
        let mut h = harness.lock();
        h.services.push(json!({"name": "hub-runs", "plugin": "hub",
            "methods": [{"name": "run_status"}, {"name": "run_receipt"}]}));
        h.runs
            .insert("hub-stale".into(), ("submitted".into(), false));
        let mut finished = batch("finished", &[], false);
        finished["messages"] = json!([
            {"id": "stale", "text": "Already done", "schedule_run": "hub-stale"},
            {"id": "reply", "text": "first|second"},
        ]);
        h.batches.insert(Some("baseline".into()), finished);
        h.stop_after_send = Some(router.stop.clone());
    }
    let chat = router.state.topics[0].destination.clone();
    assert!(router.tick().is_err());
    assert_eq!(told(&harness), ["first"]);
    let mut resumed = next_run(&directory, &harness, router);
    assert_eq!(resumed.state.topics.len(), 1);
    resumed.tick().unwrap();
    assert_eq!(resumed.state.topics[0].destination, chat);
    assert_eq!(told(&harness), ["first", "second", "tasks"]);
}
