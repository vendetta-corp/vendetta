//! Tests for the chooser schedule dialog and state updates.

use super::*;
use crossterm::event::KeyModifiers;
use serde_json::json;

#[test]
fn completed_edit_ignores_older_scans_but_accepts_later_external_edits() {
    let mut record = Record {
        schedule: Schedule {
            id: "review".into(),
            cron: None,
            at: Some("2099-01-01T09:00:00Z".into()),
            timezone: None,
            enabled: false,
            provider: "codex".into(),
            session_id: Some("exact-conversation".into()),
            session_file: None,
            reuse: false,
            cwd: "/tmp".into(),
            tmux_session: "project".into(),
            prompt: "Original prompt".into(),
            master: false,
            guard: None,
            source: None,
            plugin: None,
            headless: None,
            placement: None,
        },
        created_minute: 0,
        last_claimed_minute: None,
        last_claimed_at: None,
        last_outcome: None,
        recovery_needed: false,
        conversation: None,
        target: None,
    };
    let mut manager = Manager::new(record.schedule.clone(), true, Path::new("/unused"));
    let before_save = Instant::now();
    manager.fields[1] = "at 2099-02-01T09:00:00Z".into();
    manager.fields[8] = "Edited prompt".into();
    let mut saved = record.schedule.clone();
    saved.prompt.clone_from(&manager.fields[8]);
    saved.at = Some("2099-02-01T09:00:00Z".into());
    let (tx, rx) = mpsc::channel();
    manager.pending = Some(rx);
    manager.saving = true;
    tx.send(Ok(serde_json::to_value(&saved).unwrap())).unwrap();
    manager.poll();

    manager.refresh(std::slice::from_ref(&record), before_save);
    assert_eq!(manager.fields[8], "Edited prompt");
    assert_eq!(manager.record.as_ref().unwrap().prompt, "Edited prompt");
    assert_eq!(manager.saved.as_ref().unwrap()[8], "Edited prompt");
    assert_eq!(manager.fields[1], "at 2099-02-01T09:00:00Z");
    assert_eq!(manager.record.as_ref().unwrap().at, saved.at);

    record.schedule.prompt = "Later external edit".into();
    record.schedule.at = Some("2099-03-01T09:00:00Z".into());
    manager.refresh(
        &[record],
        manager.refresh_after + std::time::Duration::from_nanos(1),
    );
    assert_eq!(manager.fields[8], "Later external edit");
    assert_eq!(manager.fields[1], "at 2099-03-01T09:00:00Z");
    assert_eq!(
        manager.record.as_ref().unwrap().prompt,
        "Later external edit"
    );
}

fn record(id: &str) -> Record {
    Record {
        schedule: Schedule {
            id: id.into(),
            cron: Some("0 9 * * 1-5".into()),
            at: None,
            timezone: None,
            enabled: true,
            provider: "omp".into(),
            session_id: None,
            session_file: None,
            reuse: false,
            cwd: "/tmp".into(),
            tmux_session: "project".into(),
            prompt: "p".into(),
            master: false,
            guard: None,
            source: None,
            plugin: None,
            headless: None,
            placement: None,
        },
        created_minute: 0,
        last_claimed_minute: None,
        last_claimed_at: None,
        last_outcome: None,
        recovery_needed: false,
        conversation: None,
        target: None,
    }
}

#[test]
fn saving_an_incomplete_form_moves_to_the_field_to_fix() {
    let mut manager = Manager::new(record("review").schedule, true, Path::new("/unused"));
    manager.fields[3] = "new".into();
    manager.fields[0].clear();
    manager.fields[8].clear();
    manager.selected = 3;
    manager.save();
    assert_eq!(
        (manager.selected, manager.message.as_str()),
        (0, "Enter a name")
    );
    manager.fields[0] = "review".into();
    manager.save();
    assert_eq!(
        (manager.selected, manager.message.as_str()),
        (8, "Enter a prompt")
    );
    manager.fields[3] = "existing".into();
    manager.save();
    assert_eq!(
        (manager.selected, manager.message.as_str()),
        (4, "Resuming needs the exact conversation ID")
    );
    assert!(manager.pending.is_none(), "nothing was sent");
}

#[test]
fn actions_offer_only_what_applies_and_plugin_schedules_are_never_edited() {
    let manager = Manager::new(record("a").schedule, true, Path::new("/unused"));
    let keys = |record: &Record, running| -> String {
        manager
            .actions(Some(record), running)
            .iter()
            .map(|i| i.key)
            .collect()
    };
    let mut paused = record("a");
    paused.schedule.enabled = false;
    assert_eq!(keys(&record("a"), true), "erpdnw");
    assert!(
        manager
            .actions(Some(&paused), false)
            .iter()
            .any(|i| i.value == Act::Enable)
    );
    let mut recovering = paused.clone();
    recovering.recovery_needed = true;
    assert_eq!(keys(&recovering, true), "aednw");
    let mut kept = recovering.clone();
    kept.schedule.id = "hub-a".into();
    kept.schedule.plugin = Some("hub".into());
    assert_eq!(keys(&kept, false), "adnw");
    kept.recovery_needed = false;
    assert_eq!(keys(&kept, false), "rpdnw");
    // A project file's schedule: pause and run now, never edit or delete.
    let mut file = record("a");
    file.schedule.source = Some(scheduling::Source {
        kind: "file".into(),
        folder: "/p".into(),
        id: "nightly".into(),
        agent: None,
        quiet: false,
    });
    assert_eq!(keys(&file, true), "rpnw");
    file.recovery_needed = true;
    file.schedule.enabled = false;
    assert_eq!(keys(&file, true), "anw");
}

#[test]
fn list_moves_through_groups_and_letters_open_pages_without_requests() {
    let mut attention = record("b-attention");
    attention.recovery_needed = true;
    let records = vec![record("c-active"), attention, record("a-active")];
    let mut manager = Manager::new(records[0].schedule.clone(), true, Path::new("/unused"));
    let keys = Keys::default();
    let press = |c: KeyCode| KeyEvent::new(c, KeyModifiers::empty());
    assert!(!manager.key(press(KeyCode::Home), &keys, &records, true));
    assert_eq!(manager.id.as_deref(), Some("b-attention"));
    manager.key(press(KeyCode::Down), &keys, &records, true);
    assert_eq!(manager.id.as_deref(), Some("a-active"));
    manager.key(press(KeyCode::Char('d')), &keys, &records, true);
    assert!(
        matches!(manager.page, Page::Confirm(Confirmation::Remove(ref id), _) if id == "a-active")
    );
    manager.key(press(KeyCode::Esc), &keys, &records, true);
    assert!(matches!(manager.page, Page::List));
    manager.key(press(KeyCode::Char('n')), &keys, &records, true);
    assert!(matches!(manager.page, Page::Edit) && manager.id.is_none());
    assert!(manager.fields[0].is_empty() && manager.fields[8].is_empty());
    manager.key(press(KeyCode::Esc), &keys, &records, true);
    assert!(manager.key(press(KeyCode::Esc), &keys, &records, true));
    assert!(!manager.busy());
}

#[test]
fn conversation_choice_hides_and_restores_session_fields() {
    let mut seed = record("a").schedule;
    seed.session_id = Some("exact".into());
    let mut manager = Manager::new(seed, true, Path::new("/unused"));
    manager.page = Page::Edit;
    manager.selected = 3;
    let keys = Keys::default();
    let right = KeyEvent::new(KeyCode::Right, KeyModifiers::empty());
    manager.key(right, &keys, &[], true);
    assert_eq!(manager.fields[3], "new");
    assert!(manager.fields[4].is_empty() && !manager.visible().contains(&4));
    // Letters never become text in a choice field.
    manager.key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty()),
        &keys,
        &[],
        true,
    );
    assert_eq!(manager.fields[3], "new");
    manager.key(right, &keys, &[], true);
    assert_eq!(manager.fields[3], "reuse");
    assert!(manager.fields[4].is_empty() && !manager.visible().contains(&4));
    manager.key(right, &keys, &[], true);
    assert_eq!(
        (manager.fields[3].as_str(), manager.fields[4].as_str()),
        ("existing", "exact")
    );
    let left = KeyEvent::new(KeyCode::Left, KeyModifiers::empty());
    manager.key(left, &keys, &[], true);
    assert_eq!(manager.fields[3], "reuse");
}

#[test]
fn the_same_agent_each_time_saves_as_reuse_for_resumable_providers() {
    let mut seed = record("daily").schedule;
    seed.reuse = true;
    let mut manager = Manager::new(seed, true, Path::new("/unused"));
    assert_eq!(manager.fields[3], "reuse");
    assert!(!manager.visible().contains(&4));
    assert!(manager.draft().reuse && manager.draft().session_id.is_none());
    manager.fields[2] = "opencode".into();
    assert_eq!(
        manager.validate().unwrap_err(),
        (
            2,
            "The same agent each time needs Codex, OMP, Claude".into()
        )
    );
    manager.fields[2] = "claude".into();
    assert!(manager.validate().is_ok());
    let (method, params) = tool(
        Command::Update(rpc::ScheduleConfig {
            id: "daily".into(),
            cron: Some("0 9 * * *".into()),
            at: None,
            on_demand: false,
            timezone: None,
            provider: Some("claude".into()),
            session_id: None,
            new: false,
            reuse: true,
            reuse_from: None,
            session_file: None,
            cwd: "/tmp".into(),
            tmux_session: "project".into(),
            prompt: "p".into(),
            project_id: None,
            place: None,
            subdir: None,
            on_host: None,
            headless: None,
            expected: None,
        }),
        None,
    )
    .unwrap();
    assert_eq!(method, "update_schedule");
    assert_eq!(
        (params["reuse"].clone(), params["new"].clone()),
        (json!(true), json!(false))
    );
    assert!(params.get("session_id").is_none());
}

#[test]
fn on_demand_reads_and_saves_without_a_time_of_its_own() {
    let mut demand = record("hook");
    demand.schedule.cron = None;
    demand.schedule.timezone = None;
    assert_eq!(timing(&demand.schedule), ON_DEMAND);
    assert!(row_label(&demand).starts_with("on demand hook · "));
    let mut manager = Manager::new(demand.schedule, true, Path::new("/unused"));
    assert_eq!(manager.fields[1], "on demand");
    assert_eq!(split_timing(" On demand "), (None, None, None));
    let draft = manager.draft();
    assert!(draft.cron.is_none() && draft.at.is_none());
    manager.fields[1] = "on demand".into();
    manager.save();
    assert!(manager.pending.is_some(), "saved");
}

#[test]
fn a_saved_schedule_missing_from_the_snapshot_selects_nothing() {
    let records = vec![record("a-existing")];
    let mut manager = Manager::new(record("b-saved").schedule, true, Path::new("/unused"));
    assert!(manager.current(&records).is_none());
    // Its letters must not act on another schedule meanwhile.
    let keys = Keys::default();
    manager.key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty()),
        &keys,
        &records,
        true,
    );
    assert!(!matches!(manager.page, Page::Confirm(..)));
    manager.id = None;
    assert_eq!(manager.current(&records).unwrap().schedule.id, "a-existing");
}

#[test]
fn question_mark_lists_the_schedules_keys_over_the_list() {
    let records = vec![record("a")];
    let mut manager = Manager::new(records[0].schedule.clone(), true, Path::new("/unused"));
    let keys = Keys::default();
    let press = |c: KeyCode| KeyEvent::new(c, KeyModifiers::empty());
    let drawn = |manager: &Manager| {
        crate::test_support::screen(200, 40, |frame| {
            manager.draw(frame, &keys, true, &records, &[])
        })
    };
    assert!(drawn(&manager).contains("?\u{a0}keys"));
    assert!(!manager.key(press(KeyCode::Char('?')), &keys, &records, true));
    let shown = drawn(&manager);
    assert!(
        shown.contains("Schedule keys") && shown.contains("Run now"),
        "{shown}"
    );
    // Its letters wait under it; Esc closes it, not the screen.
    manager.key(press(KeyCode::Char('d')), &keys, &records, true);
    assert!(matches!(manager.page, Page::List));
    assert!(!manager.key(press(KeyCode::Esc), &keys, &records, true));
    assert!(!drawn(&manager).contains("Schedule keys"));
}

/// A schedules screen whose requests reach the test's scripted worker.
fn served(
    seed: Schedule,
    existing: bool,
) -> (
    tempfile::TempDir,
    std::sync::Arc<crate::server::fake::Worker>,
    Manager,
) {
    let folder = crate::test_support::tempdir().unwrap();
    let socket = folder.path().join("tmux");
    let worker = crate::server::fake::Worker::serve(&socket);
    let manager = Manager::new(seed, existing, &socket);
    (folder, worker, manager)
}

fn press_in(manager: &mut Manager, records: &[Record], code: KeyCode) {
    manager.key(
        KeyEvent::new(code, KeyModifiers::empty()),
        &Keys::default(),
        records,
        true,
    );
}

fn settle(manager: &mut Manager) {
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while manager.busy() {
        assert!(Instant::now() < deadline, "the request never ended");
        manager.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_new_schedule_goes_to_the_worker_with_its_literal_prompt_and_a_refusal_is_its_sentence() {
    let mut seed = record("unused").schedule;
    seed.tmux_session = "alpha".into();
    let (_folder, worker, mut manager) = served(seed, true);
    press_in(&mut manager, &[], KeyCode::Char('n'));
    assert!(matches!(manager.page, Page::Edit));
    manager.fields[0] = "created-ui".into();
    manager.fields[1] = "invalid".into();
    manager.fields[6] = "/tmp".into();
    manager.fields[7] = "alpha".into();
    let prompt = "UI ONLY NEVER DISPATCH\n\tLiteral #{pane_id}; λ";
    manager.selected = 8;
    manager.paste(prompt);
    // The worker validates the timing; its sentence shows, nothing saved.
    worker.answer("create_schedule", |_| {
        Err("Cron requires five fields: minute hour day month weekday".into())
    });
    manager.save();
    settle(&mut manager);
    assert!(manager.failed);
    assert!(
        manager.message.contains("Cron requires five fields"),
        "{}",
        manager.message
    );
    assert!(
        matches!(manager.page, Page::Edit),
        "a refused save left the form"
    );
    worker.answer("create_schedule", |params| Ok(json!({"schedule": params})));
    manager.fields[1] = "15 10 * * *".into();
    manager.save();
    settle(&mut manager);
    assert_eq!(manager.message, "Saved");
    let sent = worker.calls_of("create_schedule");
    assert_eq!(sent.len(), 2);
    let sent = &sent[1];
    assert_eq!(sent["id"], "created-ui");
    assert_eq!(sent["cron"], "15 10 * * *");
    assert_eq!(sent["prompt"], prompt, "the form changed the pasted prompt");
    assert_eq!(sent["tmux_session"], "alpha");
    assert!(sent["session_id"].is_null());
    assert!(matches!(manager.page, Page::List));
}

#[test]
fn pause_and_delete_name_the_record_confirmed_and_a_stale_one_is_refused() {
    let shown = record("missing-job");
    let (_folder, worker, mut manager) = served(shown.schedule.clone(), true);
    let records = vec![shown.clone()];
    worker.answer("disable_schedule", |params| {
        let mut schedule = params["expected"].clone();
        schedule["enabled"] = json!(false);
        Ok(json!({"schedule": schedule}))
    });
    press_in(&mut manager, &records, KeyCode::Char('p'));
    settle(&mut manager);
    assert_eq!(manager.message, "Paused");
    let paused = worker.calls_of("disable_schedule");
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0]["id"], "missing-job");
    assert_eq!(
        paused[0]["expected"]["prompt"],
        json!(shown.schedule.prompt)
    );
    // Delete asks first; Esc sends nothing.
    press_in(&mut manager, &records, KeyCode::Char('d'));
    assert!(matches!(manager.page, Page::Confirm(..)));
    press_in(&mut manager, &records, KeyCode::Esc);
    assert!(worker.calls_of("delete_schedule").is_empty());
    // Changed elsewhere since it was shown: the worker refuses, and it stays.
    worker.answer("delete_schedule", |_| {
        Err("Schedule changed since confirmation".into())
    });
    press_in(&mut manager, &records, KeyCode::Char('d'));
    press_in(&mut manager, &records, KeyCode::Enter);
    settle(&mut manager);
    assert!(
        manager.message.contains("changed since confirmation"),
        "{}",
        manager.message
    );
    assert!(manager.id.is_some(), "a refused delete forgot the schedule");
    worker.reply("delete_schedule", json!({"removed": true}));
    press_in(&mut manager, &records, KeyCode::Char('d'));
    press_in(&mut manager, &records, KeyCode::Enter);
    settle(&mut manager);
    assert_eq!(manager.message, "Deleted; its run history stays");
    assert!(manager.id.is_none());
    let deleted = worker.calls_of("delete_schedule");
    assert_eq!(deleted.len(), 2);
    assert!(
        deleted
            .iter()
            .all(|params| params["id"] == "missing-job" && params["expected"].is_object())
    );
    // Run now asks first and is never sent on Esc.
    assert!(worker.calls_of("run_schedule").is_empty());
}

#[test]
fn run_now_asks_first_and_says_what_the_run_did() {
    let shown = record("job");
    let (_folder, worker, mut manager) = served(shown.schedule.clone(), true);
    let records = vec![shown];
    press_in(&mut manager, &records, KeyCode::Char('r'));
    let Page::Confirm(_, text) = &manager.page else {
        panic!("run now did not ask first")
    };
    assert!(text.contains("Sends the prompt for job once now"), "{text}");
    press_in(&mut manager, &records, KeyCode::Esc);
    assert!(worker.calls_of("run_schedule").is_empty());
    worker.reply(
        "run_schedule",
        json!({"outcomes": [{"status": "submitted"}]}),
    );
    press_in(&mut manager, &records, KeyCode::Char('r'));
    press_in(&mut manager, &records, KeyCode::Enter);
    settle(&mut manager);
    assert_eq!(worker.calls_of("run_schedule").len(), 1);
    assert!(
        manager.message.starts_with("Ran now: "),
        "{}",
        manager.message
    );
}

/// The detail pane as it reads, once `manager`'s read of the runs is in.
fn detail(manager: &mut Manager, records: &[Record], own: &[vendetta_schedule::Run]) -> String {
    for _ in 0..500 {
        manager.poll();
        if manager.runs.settled() {
            break;
        }
        // sleep-ok: polled as the loop does, until the answer is in.
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    crate::test_support::screen(160, 40, |frame| {
        manager.draw(frame, &Keys::default(), true, records, own)
    })
}

#[test]
fn a_schedules_runs_are_every_workers_and_one_that_did_not_answer_is_named() {
    let dir = crate::test_support::tempdir().unwrap();
    let socket = dir.path().join("tmux.sock");
    let worker = crate::server::fake::Worker::serve(&socket);
    let run = |ms: i64, status: &str| {
        json!({"id": "a", "occurrence": format!("minute:{ms}"), "scheduled_minute": null,
               "started_ms": ms, "finished_ms": null, "provider": "omp", "session_id": null,
               "status": status, "receipt": null, "error": null})
    };
    let mut selected = record("a");
    let mut manager = Manager::new(selected.schedule.clone(), true, &socket);
    let drawn = crate::test_support::screen(160, 40, |frame| {
        manager.draw(
            frame,
            &Keys::default(),
            true,
            std::slice::from_ref(&selected),
            &[],
        )
    });
    assert!(drawn.contains("Reading its runs…"), "{drawn}");
    assert!(!drawn.contains("No runs yet"), "{drawn}");

    // Another worker did not answer: whether it ran there is not known.
    worker.reply(
        "schedule_history",
        json!({"history": [], "unanswered": [{"id": "w2", "name": "mini", "why": "It hung."}]}),
    );
    let drawn = detail(&mut manager, std::slice::from_ref(&selected), &[]);
    assert!(drawn.contains("mini did not answer; the runs"), "{drawn}");
    assert!(!drawn.contains("No runs yet"), "{drawn}");
    // Read once, not again for the same record.
    let later = |manager: &Manager| manager.refresh_after + std::time::Duration::from_nanos(1);
    manager.refresh(std::slice::from_ref(&selected), later(&manager));
    detail(&mut manager, std::slice::from_ref(&selected), &[]);
    assert_eq!(
        worker.calls_of("schedule_history"),
        vec![json!({"id": "a"})]
    );

    // It ran there since: read again, beside this worker's own newer listing.
    worker.reply(
        "schedule_history",
        json!({"history": [run(1_000, "uncertain"), run(2_000, "failed")]}),
    );
    selected.last_outcome = Some(
        serde_json::from_value(json!({"at_ms": 2_000, "occurrence": "minute:2000",
                                      "status": "failed"}))
        .unwrap(),
    );
    manager.refresh(std::slice::from_ref(&selected), later(&manager));
    let own = [vendetta_schedule::Run {
        id: "a".into(),
        started_ms: 1_000,
        status: "submitted".into(),
        error: None,
    }];
    let drawn = detail(&mut manager, std::slice::from_ref(&selected), &own);
    let labels: Vec<usize> = ["failed", "submitted"]
        .iter()
        .map(|status| drawn.find(&run_label(status).0).expect(status))
        .collect();
    assert!(labels.is_sorted(), "newest first: {drawn}");
    assert!(!drawn.contains(&run_label("uncertain").0), "{drawn}");
    assert_eq!(worker.calls_of("schedule_history").len(), 2);

    // Nothing ran anywhere, every worker says.
    worker.reply("schedule_history", json!({"history": []}));
    let other = record("b");
    manager.select(&other);
    let drawn = detail(&mut manager, &[selected, other], &[]);
    assert!(drawn.contains("No runs yet"), "{drawn}");
    // A read that failed says so.
    worker.answer("schedule_history", |_| Err("the worker is busy".into()));
    let third = record("c");
    manager.select(&third);
    let drawn = detail(&mut manager, &[third], &[]);
    assert!(
        drawn.contains("runs are missing: the worker is busy"),
        "{drawn}"
    );
    assert!(!drawn.contains("No runs yet"), "{drawn}");
}
