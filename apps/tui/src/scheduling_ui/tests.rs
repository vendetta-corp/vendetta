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
    assert_eq!(split_timing(" On Demand "), (None, None, None));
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
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
        terminal
            .draw(|frame| manager.draw(frame, &keys, true, &records, &[]))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..40)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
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
