//! Tests for worker notification formatting and activity tracking.

use super::*;
use vendetta_agents::agents::{discovery::State, relay};

fn entry(activity: Option<Activity>, updated_ms: i64) -> Entry {
    Entry {
        boot: "boot".into(),
        server: "/tmp/test,socket,12,34,boot".into(),
        managed: false,
        pane: "%1".into(),
        tmux_session: "$1".into(),
        provider: "fixture".into(),
        pid: 42,
        process_start: "100".into(),
        session_id: "conversation".into(),
        session_profile_id: None,
        cwd: "PRIVATE_CWD".into(),
        session_file: "PRIVATE_FILE".into(),
        exited: false,
        state: State::Approval,
        activity,
        detail: "PRIVATE_PROMPT".into(),
        updated_ms,
        title: "PRIVATE_TITLE".into(),
        project: "PRIVATE_PROJECT".into(),
        tab: "PRIVATE_TAB".into(),
        background: Vec::new(),
        turn: None,
    }
}

/// A manager last seen by an older scan, which knew only its process, leaves
/// the members saved under its conversation.
#[test]
fn an_exited_manager_known_by_its_process_alone_leaves_its_members() {
    let _world = crate::world::World::new();
    vendetta_agents::agents::teams::update(|teams| teams.assign("lead", &["member".to_owned()]))
        .unwrap();
    vendetta_agents::agents::joining::rename(&[("process".to_owned(), "lead".to_owned())]);
    let keys = vendetta_agents::agents::joining::keys("process", "process");
    assert_eq!(router::members_left(&keys), 1);
}

#[test]
fn a_sandbox_sends_a_bounded_number_of_alerts() {
    let inner = vendetta_protocol::process_key("b", "fixture", 7, "9");
    let sandbox = vendetta_protocol::sandbox_key("g", &inner).unwrap();
    let mut budget = SandboxBudget::default();
    let now = Instant::now();
    for _ in 0..SANDBOX_ALERTS_PER_MINUTE {
        assert!(budget.allow(&sandbox, now));
    }
    assert!(!budget.allow(&sandbox, now));
    assert!(
        budget.allow(&inner, now),
        "the host's own agents are not bounded"
    );
    assert!(budget.allow(&sandbox, now + Duration::from_secs(61)));
}

#[test]
fn the_sandbox_budget_bounds_only_alerts_to_the_owner() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let inner = vendetta_protocol::conversation_key("b", "claude", 7, "9", "c1");
    let sandbox = vendetta_protocol::sandbox_key("g", &inner).unwrap();
    let alert = |key: &str| Alert {
        key: key.to_owned(),
        updated_ms: 1,
        message: Arc::new(
            Message::from_parts(
                "fixture",
                Activity::Completed,
                "t",
                key,
                None,
                false,
                &settings,
            )
            .unwrap(),
        ),
        hud: None,
        expiry: EXPIRY,
    };
    let mut awaiting = Awaiting::default();
    for _ in 0..SANDBOX_ALERTS_PER_MINUTE {
        assert!(router.alert_owner(alert(&sandbox), &mut awaiting));
    }
    assert!(
        !router.alert_owner(alert(&sandbox), &mut awaiting),
        "past its budget, the owner hears no more of the sandbox"
    );
    assert!(router.alert_owner(alert(&inner), &mut awaiting));
}

#[test]
fn a_status_probe_does_not_make_a_starting_worker_quit() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let paths = Paths::at(dir.path().join("notifications")).unwrap();
    // A probe that holds the lock for an instant, as status does.
    let probe = paths.lock("worker.lock").unwrap().unwrap();
    let release = vendetta_instance::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(probe);
    });
    let lock = paths.worker_lock().unwrap();
    release.join().unwrap();
    assert!(
        lock.is_some(),
        "a brief probe was taken for a running worker"
    );
    drop(lock);
    // A worker holding it throughout is still seen.
    let held = paths.lock("worker.lock").unwrap().unwrap();
    assert!(paths.worker_lock().unwrap().is_none());
    drop(held);
}

#[test]
fn baseline_legacy_and_linked_panes_do_not_generate_notifications() {
    vendetta_layers_testing::serve();
    let mut scanner = Scanner::new(1000);
    assert!(
        scanner
            .accept(&entry(Some(Activity::Approval), 999), 1100)
            .is_none()
    );
    assert!(scanner.accept(&entry(None, 1001), 1100).is_none());
    let first = entry(Some(Activity::Approval), 1001);
    assert!(scanner.accept(&first, 1100).is_some());
    let mut linked = first.clone();
    linked.pane = "%2".into();
    linked.tmux_session = "$2".into();
    linked.title = "renamed".into();
    assert!(scanner.accept(&linked, 1100).is_none());
    linked.session_id = "another-conversation".into();
    assert!(scanner.accept(&linked, 1100).is_some());
    linked.server = "/tmp/other,12,34,boot".into();
    assert!(scanner.accept(&linked, 1100).is_none());
}

#[test]
fn changed_journals_preserve_every_new_attention_transition() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let journal = dir.path().join("hook-codex-42-100.json");
    let mut entries = vec![entry(Some(Activity::Completed), 999)];
    fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
    let mut scanner = Scanner::new(1000);
    let mut received = Vec::new();
    scanner
        .scan(dir.path(), 1000, |entry, _| {
            received.push(entry.activity.unwrap())
        })
        .unwrap();
    assert!(received.is_empty());
    entries.extend([
        entry(Some(Activity::Approval), 1001),
        entry(Some(Activity::Working), 1002),
        entry(Some(Activity::Completed), 1003),
        entry(Some(Activity::Error), 1003),
    ]);
    fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
    scanner
        .scan(dir.path(), 1004, |entry, _| {
            received.push(entry.activity.unwrap())
        })
        .unwrap();
    scanner
        .scan(dir.path(), 1005, |entry, _| {
            received.push(entry.activity.unwrap())
        })
        .unwrap();
    assert_eq!(
        received,
        [Activity::Approval, Activity::Completed, Activity::Error]
    );
    // A hook written just after the poll's timestamp must not be lost to the
    // unchanged-file cache on the next poll.
    entries.push(entry(Some(Activity::Input), 1006));
    fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
    scanner
        .scan(dir.path(), 1005, |entry, _| {
            received.push(entry.activity.unwrap())
        })
        .unwrap();
    scanner
        .scan(dir.path(), 1007, |entry, _| {
            received.push(entry.activity.unwrap())
        })
        .unwrap();
    assert_eq!(
        received,
        [
            Activity::Approval,
            Activity::Completed,
            Activity::Error,
            Activity::Input
        ]
    );
    fs::remove_file(journal).unwrap();
    scanner
        .scan(dir.path(), 62_000, |_, _| panic!("expired event replayed"))
        .unwrap();
    assert!(scanner.files.is_empty());
    assert!(scanner.seen.is_empty());
    let mut restarted = Scanner::new(1004);
    assert!(restarted.accept(&entries[1], 1005).is_none());
}

#[test]
fn payload_is_private_by_default_and_title_is_explicitly_sanitized() {
    vendetta_layers_testing::serve();
    let mut event = entry(Some(Activity::Approval), 1001);
    let message = Message::from_entry(&event, None, &Settings::default()).unwrap();
    assert!(!message.title.contains("PRIVATE"));
    assert!(!message.body.contains("PRIVATE"));
    let settings = Settings {
        label: "Chosen sandbox label".into(),
        include_title: true,
        ..Settings::default()
    };
    event.title = format!("✳ A\r\n\t\u{202e}{}", "z".repeat(200));
    let message = Message::from_entry(&event, None, &settings).unwrap();
    assert!(!message.title.contains(&settings.label));
    let (_, label) = message.body.split_once('\n').unwrap();
    assert_eq!(label, settings.label);
    let (title, event) = message.title.split_once(" · ").unwrap();
    assert_eq!(event, "needs approval");
    assert_eq!(title.chars().count(), 120);
    assert!(title.chars().all(visible));
    assert!(title.starts_with('A'), "status glyphs dropped");
    assert!(!message.body.contains("PRIVATE"));
}

fn listing(agents: &[(&str, &str, bool, &str)]) -> Vec<serde_json::Value> {
    agents
        .iter()
        .map(|(process, state, question, detail)| {
            serde_json::json!({"process_key": process, "provider": "fixture",
                    "conversation_key": format!("conversation-{process}"), "state": state,
                    "question_pending": question, "detail": detail, "title": "Refactor"})
        })
        .collect()
}

fn kinds(alerts: Vec<Observed>) -> Vec<(String, u8)> {
    alerts
        .into_iter()
        .map(|alert| (alert.process, alert.activity as u8))
        .collect()
}

#[test]
fn an_agent_exits_when_it_leaves_the_listing_and_its_process_is_gone() {
    vendetta_layers_testing::serve();
    let boot = vendetta_ui_common::process::boot_id();
    let mut child = vendetta_instance::command("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let gone = vendetta_protocol::process_key(boot, "fixture", dead, "1");
    let me = std::process::id();
    let alive = vendetta_protocol::process_key(
        boot,
        "fixture",
        me,
        &vendetta_agents::agents::discovery::process_start(me),
    );
    let mut transitions = Transitions::default();
    let now = Instant::now();
    transitions.observe(
        &listing(&[(&gone, "idle", false, ""), (&alive, "idle", false, "")]),
        now,
    );
    transitions.observe(&[], now);
    let exits = transitions.exits();
    assert_eq!(
        kinds(exits.clone()),
        [(gone.clone(), Activity::Stopped as u8)]
    );
    assert_eq!(exits[0].key, format!("conversation-{gone}"));
    assert_eq!(exits[0].title, "Refactor");
    assert!(transitions.exits().is_empty(), "each exit once");
    // A process still running that a listing missed has not exited.
    transitions.observe(&listing(&[(&alive, "idle", false, "")]), now);
    transitions.observe(&[], now);
    assert!(transitions.exits().is_empty());
    // A zombie has, before its parent reaps it.
    let mut child = vendetta_instance::command("true").spawn().unwrap();
    let pid = child.id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let zombie = vendetta_protocol::process_key(boot, "fixture", pid, &start);
    transitions.observe(&listing(&[(&zombie, "idle", false, "")]), now);
    while vendetta_protocol_rt::process::running_start(pid).as_deref() != Some("") {
        std::thread::yield_now();
    }
    transitions.observe(&[], now);
    assert_eq!(
        kinds(transitions.exits()),
        [(zombie, Activity::Stopped as u8)]
    );
    child.wait().unwrap();
}

#[test]
fn alerts_wait_until_their_chat_is_shown_or_the_wait_ends() {
    let start = Instant::now();
    let message = |title: &str| {
        Arc::new(Message {
            title: title.into(),
            body: String::new(),
            chat: None,
        })
    };
    let titles = |released: Vec<Released>| {
        released
            .iter()
            .map(|(message, _, _)| message.title.clone())
            .collect::<Vec<_>>()
    };
    let mut awaiting = Awaiting::default();
    for key in ["a", "b", "c"] {
        awaiting.hold((key.into(), 10), message(key), start + EXPIRY, None, start);
    }
    // a's chat was shown as listed when it fired; b's only as listed before.
    let shown = |key: &str, updated_ms: i64| {
        Some(match key {
            "a" => updated_ms <= 10,
            "b" => updated_ms <= 5,
            _ => false,
        })
    };
    assert_eq!(titles(awaiting.released(start, shown)), ["a"]);
    assert!(awaiting.released(start + SHOWN_WAIT / 2, shown).is_empty());
    let late = awaiting.released(start + SHOWN_WAIT, shown);
    assert!(
        late.iter()
            .all(|(_, deadline, _)| *deadline == start + EXPIRY)
    );
    assert_eq!(titles(late), ["b", "c"]);
    // With no plugin that shows replies, nothing waits.
    awaiting.hold(("d".into(), 10), message("d"), start + EXPIRY, None, start);
    assert_eq!(titles(awaiting.released(start, |_, _| None)), ["d"]);
    assert!(awaiting.held.is_empty());
}

#[test]
fn a_quiet_turn_ends_without_an_alert_or_holding_back_the_next() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let quiet = |state: &str, quiet: bool| {
        let mut agents = listing(&[("m", state, false, "")]);
        agents[0]["quiet"] = serde_json::json!(quiet);
        agents
    };
    transitions.observe(&quiet("idle", false), start);
    transitions.observe(&quiet("running", true), start);
    transitions.observe(&quiet("idle", true), start);
    assert!(transitions.due(start + HOLD).is_empty(), "quiet");
    transitions.observe(&quiet("running", false), start + HOLD);
    transitions.observe(&quiet("idle", false), start + HOLD);
    assert_eq!(
        kinds(transitions.due(start + HOLD * 2)),
        [("m".to_owned(), Activity::Completed as u8)],
        "the next turn alerts at once"
    );
}

#[test]
fn a_turn_that_ends_while_its_state_is_unknown_is_told() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    // Its helper restarts, as a deploy replaces it, while the turn ends.
    transitions.observe(&listing(&[("a", "unknown", false, "")]), start);
    assert_eq!(transitions.running(), ["a"]);
    transitions.observe(&listing(&[("a", "idle", false, "")]), start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("a".to_owned(), Activity::Completed as u8)]
    );
    // Unknown and back to the same state is nothing.
    transitions.observe(&listing(&[("a", "unknown", false, "")]), start + HOLD);
    transitions.observe(&listing(&[("a", "idle", false, "")]), start + HOLD);
    assert!(transitions.due(start + HOLD * 3).is_empty());
}

#[test]
fn a_restarted_worker_tells_of_turns_that_ended_while_it_was_down() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let boot = vendetta_ui_common::process::boot_id();
    let me = std::process::id();
    let alive = vendetta_protocol::process_key(
        boot,
        "fixture",
        me,
        &vendetta_agents::agents::discovery::process_start(me),
    );
    let kept = || Kept {
        saved_ms: now_ms - 2_000,
        processes: vec!["a".into(), alive.clone()],
        ..Kept::default()
    };
    let mut transitions = Transitions::resumed(Some(kept()), now_ms);
    // Its first listing misses an agent whose process still runs, as before
    // its terminal is back.
    transitions.observe(
        &listing(&[("a", "idle", false, ""), ("b", "idle", false, "")]),
        start,
    );
    transitions.observe(
        &listing(&[
            ("a", "idle", false, ""),
            ("b", "idle", false, ""),
            (&alive, "unknown", false, ""),
        ]),
        start,
    );
    transitions.observe(
        &listing(&[
            ("a", "idle", false, ""),
            ("b", "idle", false, ""),
            (&alive, "idle", false, ""),
        ]),
        start,
    );
    let mut told = kinds(transitions.due(start + HOLD));
    told.sort();
    let mut expected = vec![
        ("a".to_owned(), Activity::Completed as u8),
        (alive.clone(), Activity::Completed as u8),
    ];
    expected.sort();
    assert_eq!(told, expected, "b was no turn the last worker saw");
    // A list kept long ago, or none, leaves the first listing a baseline.
    for kept in [
        Some(Kept {
            saved_ms: now_ms - RUNNING_FRESH_MS - 1,
            ..kept()
        }),
        None,
    ] {
        let mut transitions = Transitions::resumed(kept, now_ms);
        transitions.observe(&listing(&[("a", "idle", false, "")]), start);
        assert!(transitions.due(start + HOLD).is_empty());
    }
}

#[test]
fn observed_turns_alert_once_after_the_hold_unless_a_hook_did() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(
        &listing(&[("a", "idle", false, ""), ("b", "running", false, "")]),
        start,
    );
    assert!(
        transitions.pending.is_empty(),
        "the first listing is a baseline"
    );
    transitions.observe(
        &listing(&[("a", "running", false, ""), ("b", "idle", false, "")]),
        start,
    );
    assert!(
        transitions.due(start + HOLD / 2).is_empty(),
        "held for hooks"
    );
    transitions.observe(
        &listing(&[("a", "idle", false, ""), ("b", "idle", false, "")]),
        start + HOLD / 2,
    );
    transitions.alerted(
        held_by("conversation-a"),
        Activity::Completed,
        start + HOLD / 2,
        0,
    );
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("b".to_owned(), Activity::Completed as u8)]
    );
    assert!(
        transitions.due(start + HOLD * 2).is_empty(),
        "a's hook alert won"
    );
}

#[test]
fn a_turn_that_failed_before_a_listing_saw_it_run_is_told_once_each_time() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let boot = vendetta_ui_common::process::boot_id();
    let me = std::process::id();
    let own = vendetta_ui_common::process::process_start(me);
    let process = vendetta_protocol::process_key(boot, "fixture", me, &own);
    let error = "Agent error · needs attention";
    let done = "Turn complete · ready for you";
    let shown = |detail: &str, ago_ms: i64| {
        let mut agents = listing(&[(&process, "input", false, detail)]);
        agents[0]["updated_ms"] = (now_ms - ago_ms).into();
        agents
    };
    let mut transitions = Transitions::default();
    // What discovery knows failed, and how long ago; and what a listing shows.
    let mut told = |turn: &str, ago_ms: i64, agents: &[serde_json::Value]| {
        transitions
            .failed_now
            .insert(process.clone(), (turn.to_owned(), now_ms - ago_ms));
        transitions.observe(agents, start);
        kinds(transitions.due(start + HOLD)).len()
    };
    // What the first listing shows failed is no news.
    assert_eq!(told("t1", 100_000, &shown(error, 100_000)), 0);
    assert_eq!(told("t1", 100_000, &shown(error, 100_000)), 0);
    // The next turn fails too, and another 5 s later: each is told, once.
    assert_eq!(told("t2", 60_000, &shown(error, 60_000)), 1);
    let rewritten = told("t2", 58_500, &shown(error, 58_500));
    assert_eq!(rewritten, 0, "its record rewritten");
    assert_eq!(told("t3", 53_500, &shown(error, 53_500)), 1);
    // Missed by a listing, it is not told again.
    assert_eq!(told("t3", 53_500, &[]), 0);
    let listed = told("t3", 20_000, &shown(error, 20_000));
    assert_eq!(listed, 0, "listed again");
    // Discovery knows of the next before the listing that shows it comes: one
    // read late shows the turn before, done or failed.
    assert_eq!(told("t4", 10_000, &shown(done, 15_000)), 0);
    assert_eq!(told("t4", 10_000, &shown(error, 20_000)), 0);
    assert_eq!(told("t4", 10_000, &shown(error, 10_000)), 1);
    // A record written now of a turn that failed long ago.
    assert_eq!(told("t5", 86_400_000, &shown(done, 5_000)), 0);
    assert_eq!(told("t5", 86_400_000, &shown(error, 86_400_000)), 0);
    // One its login refused reads otherwise, and is told as any.
    let mut refused = shown("Login expired", 2_000);
    refused[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    assert_eq!(told("t6", 2_000, &refused), 1);
    assert_eq!(told("t6", 2_000, &refused), 0);
}

#[test]
fn another_approval_beside_an_open_one_alerts_once_its_listing_shows_it() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut transitions = Transitions::default();
    let mut told = |opened_ago: i64, shown_ago: i64| {
        let mut agents = listing(&[("a", "approval", false, "")]);
        agents[0]["updated_ms"] = (now_ms - shown_ago).into();
        transitions
            .opened_now
            .insert("a".into(), now_ms - opened_ago);
        transitions.observe(&agents, start);
        kinds(transitions.due(start + HOLD)).len()
    };
    assert_eq!(told(900_000, 900_000), 0, "open at the first listing");
    // Known before the listing that shows it, then shown, once.
    assert_eq!(told(600_000, 900_000), 0);
    assert_eq!(told(600_000, 600_000), 1);
    assert_eq!(told(600_000, 600_000), 0);
    // One of them closed: the listing moves on, and nothing new opened.
    assert_eq!(told(600_000, 300_000), 0);
    assert_eq!(told(100_000, 100_000), 1);
}

#[test]
fn a_refused_login_seen_in_the_listing_alone_is_an_error() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    let mut ended = listing(&[("a", "input", false, "Login expired")]);
    ended[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    transitions.observe(&ended, start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("a".to_owned(), Activity::Error as u8)]
    );
}

/// Claude may say its turn ended before it says the login was refused.
#[test]
fn a_login_told_refused_after_the_turns_end_is_an_error() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    let mut ended = listing(&[("a", "idle", false, "Finished")]);
    ended[0]["updated_ms"] = now_ms.into();
    transitions.observe(&ended, start);
    // Its record keeps its time as only the refusal is added.
    ended[0]["detail"] = "Login expired".into();
    ended[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    transitions.observe(&ended, start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("a".to_owned(), Activity::Error as u8)],
        "the failure alone, not also a finished turn"
    );
    // Listed again, or after a moment unknown or at an approval, it is no news;
    // nor does it make the next turn's end one.
    transitions.observe(&ended, start);
    for between in ["unknown", "approval"] {
        transitions.observe(&listing(&[("a", between, false, "")]), start);
        transitions.pending.clear();
        transitions.observe(&ended, start);
    }
    assert_eq!(kinds(transitions.due(start + HOLD)), []);
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    transitions.observe(&listing(&[("a", "idle", false, "Finished")]), start);
    let later = start + HOLD + REPEAT;
    assert_eq!(
        kinds(transitions.due(later)),
        [("a".to_owned(), Activity::Completed as u8)]
    );
}

/// A turn that finished, then one refused before a listing showed it running:
/// both are told.
#[test]
fn a_refused_login_takes_no_earlier_turns_end() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    let mut ended = listing(&[("a", "idle", false, "Finished")]);
    ended[0]["updated_ms"] = (now_ms - 2_000).into();
    transitions.observe(&ended, start);
    ended[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    ended[0]["updated_ms"] = now_ms.into();
    transitions.observe(&ended, start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [
            ("a".to_owned(), Activity::Completed as u8),
            ("a".to_owned(), Activity::Error as u8)
        ]
    );
}

/// A worker that starts while the agent's state is unknown hears nothing new
/// in a refusal from before it.
#[test]
fn an_old_refused_login_first_listed_after_an_unknown_state_is_no_news() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "unknown", false, "")]), start);
    let mut ended = listing(&[("a", "idle", false, "Login expired")]);
    ended[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    for _ in 0..2 {
        transitions.observe(&ended, start);
        assert_eq!(kinds(transitions.due(start + HOLD)), []);
    }
}

/// The end was told as finished already: the failure is still news.
#[test]
fn a_login_told_refused_after_its_turn_was_told_finished_still_alerts() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    let mut ended = listing(&[("a", "idle", false, "Finished")]);
    transitions.observe(&ended, start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("a".to_owned(), Activity::Completed as u8)]
    );
    ended[0]["auth_failed"] = serde_json::json!({"login_renewed": false});
    transitions.observe(&ended, start + HOLD);
    assert_eq!(
        kinds(transitions.due(start + HOLD + HOLD)),
        [("a".to_owned(), Activity::Error as u8)]
    );
}

#[test]
fn an_alert_holds_back_none_of_its_sessions_copy_elsewhere() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let host = vendetta_protocol::serialized_key("conversation", &["claude", "one"]);
    let boxed = vendetta_protocol::sandbox_key("shop", &host).unwrap();
    for (told, alerts) in [(&boxed, 1), (&host, 0)] {
        let mut transitions = Transitions::default();
        let at = |state: &str| {
            let mut agents = listing(&[("a", state, false, "")]);
            agents[0]["conversation_key"] = host.as_str().into();
            agents
        };
        transitions.observe(&at("running"), start);
        transitions.observe(&at("idle"), start);
        transitions.alerted(held_by(told), Activity::Completed, start, 0);
        assert_eq!(transitions.due(start + HOLD).len(), alerts, "{told}");
    }
}

/// The repeat window counts when events happened: a notifier behind takes
/// two questions asked seconds apart in one go, and both alert; the same
/// question its hook already told does not.
#[test]
fn questions_apart_in_time_alert_though_seen_together() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let asking = |state: &str, question: bool, at_ms: i64| {
        let mut agents = listing(&[("a", state, question, "")]);
        agents[0]["updated_ms"] = at_ms.into();
        agents
    };
    let repeat = REPEAT.as_millis() as i64;
    transitions.observe(&asking("idle", false, 1_000), start);
    // Behind: the first question, the idle after it, and a second one long
    // after, all seen at once.
    transitions.observe(&asking("input", true, 2_000), start);
    transitions.observe(&asking("idle", false, 3_000), start);
    transitions.observe(&asking("input", true, 2_000 + repeat + 1), start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [
            ("a".to_owned(), Activity::Input as u8),
            ("a".to_owned(), Activity::Input as u8)
        ]
    );
    // Its hook told this one already: no second alert.
    transitions.alerted(
        held_by("conversation-a"),
        Activity::Input,
        start + HOLD,
        9_000,
    );
    transitions.observe(&asking("idle", false, 9_010), start + HOLD);
    transitions.observe(&asking("input", true, 9_020), start + HOLD);
    assert!(transitions.due(start + HOLD * 2).is_empty());
}

/// Agent `a` in `state`, with a question or none, by a record of `at_ms`.
fn waiting_at(state: &str, question: bool, at_ms: i64) -> Vec<serde_json::Value> {
    let mut agents = listing(&[("a", state, question, "")]);
    agents[0]["updated_ms"] = at_ms.into();
    agents
}

/// What is due once `listings` follow each other in one go, for the owner.
fn told_of(transitions: &mut Transitions, listings: &[(&str, bool, i64)]) -> Vec<Activity> {
    let start = Instant::now();
    for (state, question, at_ms) in listings {
        transitions.observe(&waiting_at(state, *question, *at_ms), start);
    }
    let due = transitions.due(start + HOLD);
    due.iter()
        .filter(|alert| !alert.managers_only)
        .map(|alert| alert.activity)
        .collect()
}

/// The repeat window holds back an event told twice, never another kind of
/// event, nor a question or approval after the agent went on from the last.
#[test]
fn an_approval_question_or_limit_soon_after_another_event_is_told() {
    vendetta_layers_testing::serve();
    let waits = [
        ("approval", false, Activity::Approval),
        ("input", true, Activity::Input),
        ("limited", false, Activity::Limited),
    ];
    for (state, question, activity) in waits {
        let mut transitions = Transitions::default();
        let turn = [("running", false, 1_000), ("idle", false, 10_000)];
        assert_eq!(told_of(&mut transitions, &turn), [Activity::Completed]);
        // The next turn waits a second later, and once more after it went on.
        let next = [("running", false, 10_500), (state, question, 11_000)];
        assert_eq!(told_of(&mut transitions, &next), [activity], "{state}");
        let again = [("running", false, 14_000), (state, question, 15_000)];
        assert_eq!(told_of(&mut transitions, &again), [activity], "{state}");
    }
    // Another approval opened beside the first, which still waits.
    let mut transitions = Transitions::default();
    transitions.opened_now.insert("a".into(), 2_000);
    let first = [("running", false, 1_000), ("approval", false, 2_000)];
    assert_eq!(told_of(&mut transitions, &first), [Activity::Approval]);
    transitions.opened_now.insert("a".into(), 6_000);
    let beside = [("approval", false, 6_000)];
    assert_eq!(told_of(&mut transitions, &beside), [Activity::Approval]);
    // The end of a turn after a question or a failure is another event too.
    for (told, at_ms) in [(Activity::Input, 6_000), (Activity::Error, 6_000)] {
        let mut transitions = Transitions::default();
        transitions.observe(&waiting_at("running", false, 1_000), Instant::now());
        transitions.ended("a", told, at_ms);
        transitions.alerted(held_by("conversation-a"), told, Instant::now(), at_ms);
        let mut running = waiting_at("running", false, 7_000);
        running[0]["turn_started_ms"] = 7_000.into();
        transitions.observe(&running, Instant::now());
        let end = [("idle", false, 12_000)];
        assert_eq!(told_of(&mut transitions, &end), [Activity::Completed]);
    }
}

/// agy's permission prompt, which only its screen shows, is listed as `input`
/// with no question pending: a wait, not the end of a turn.
#[test]
fn a_prompt_only_the_screen_shows_is_told_as_a_wait() {
    vendetta_layers_testing::serve();
    let at = |state: &str, detail: &str, at_ms: i64| {
        let mut agents = waiting_at(state, false, at_ms);
        agents[0]["detail"] = detail.into();
        agents
    };
    let told = |transitions: &mut Transitions, listings: &[(&str, &str, i64)]| {
        let start = Instant::now();
        for (state, detail, at_ms) in listings {
            transitions.observe(&at(state, detail, *at_ms), start);
        }
        let due = transitions.due(start + HOLD);
        due.iter()
            .map(|alert| (alert.activity, alert.managers_only))
            .collect::<Vec<_>>()
    };
    let tool = "Tool: run_command";
    let mut transitions = Transitions::default();
    let end = [
        ("running", "Working", 1_000),
        ("input", "Turn complete · ready for you", 10_000),
    ];
    assert_eq!(told(&mut transitions, &end), [(Activity::Completed, false)]);
    // The next turn asks for a permission, dated by the call that needs it,
    // and once allowed for another.
    for at_ms in [15_000, 19_000] {
        let asks = [
            ("running", tool, at_ms),
            ("input", "Permission needed", at_ms),
        ];
        assert_eq!(told(&mut transitions, &asks), [(Activity::Input, false)]);
        // The allowed command still runs, and one reading takes it for a prompt.
        assert_eq!(told(&mut transitions, &asks), []);
    }
}

/// One event a hook and a listing tell, or the listing shows again, alerts once.
#[test]
fn one_wait_shown_twice_is_told_once() {
    vendetta_layers_testing::serve();
    let hook = |activity: Activity, at_ms: i64| {
        let mut transitions = Transitions::default();
        transitions.observe(&waiting_at("running", false, 1_000), Instant::now());
        transitions.alerted(held_by("conversation-a"), activity, Instant::now(), at_ms);
        transitions
    };
    // A screen's approval has the date of the record before it.
    let mut transitions = hook(Activity::Approval, 9_000);
    assert_eq!(told_of(&mut transitions, &[("approval", false, 1_000)]), []);
    // A terminal that shows the session too dates it a moment later.
    let mut transitions = hook(Activity::Approval, 9_000);
    let copy = [("running", false, 9_010), ("approval", false, 9_020)];
    assert_eq!(told_of(&mut transitions, &copy), []);
    // agy's question is listed with none pending, by the same record.
    let mut transitions = hook(Activity::Input, 9_000);
    let asked = [("input", false, 9_000)];
    assert_eq!(told_of(&mut transitions, &asked), []);
    // Nor by the next worker.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let kept = hook(Activity::Input, 9_000).kept(&HashSet::new(), now_ms);
    let mut next = Transitions::resumed(Some(kept), now_ms);
    assert_eq!(told_of(&mut next, &asked), []);
    // A question an approval covered for a while is the same one.
    let mut transitions = Transitions::default();
    let covered = [
        ("running", false, 1_000),
        ("input", true, 2_000),
        ("approval", false, 5_000),
        ("input", true, 9_000),
    ];
    assert_eq!(
        told_of(&mut transitions, &covered),
        [Activity::Input, Activity::Approval]
    );
}

/// A turn that fails right after another ended is news of its own: only its
/// hook's copy, a failure of the same moment, holds it back.
#[test]
fn a_turn_that_failed_right_after_another_ended_is_told() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let at = |state: &str, detail: &str, at_ms: i64| {
        let mut agents = listing(&[("a", state, false, "")]);
        agents[0]["detail"] = detail.into();
        agents[0]["updated_ms"] = at_ms.into();
        agents
    };
    let failed = ("a".to_owned(), Activity::Error as u8);
    transitions.observe(&at("running", "", 1_000), start);
    transitions.observe(&at("idle", "", 10_000), start);
    transitions.observe(&at("running", "", 10_200), start);
    transitions.observe(&at("idle", "Agent error", 11_000), start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("a".to_owned(), Activity::Completed as u8), failed]
    );
    // Its hook told this one already: no second alert.
    let later = start + HOLD * 2;
    let told = failure("a", None, 21_000);
    assert_eq!(transitions.failure(told, Some(20_000)), Some(false));
    let mut running = at("running", "", 20_000);
    running[0]["turn_started_ms"] = 20_000.into();
    transitions.observe(&running, later);
    transitions.observe(&at("idle", "Agent error", 21_010), later);
    assert!(transitions.due(later + HOLD).is_empty());
}

fn failure(process: &str, turn: Option<&str>, at_ms: i64) -> Failure {
    Failure {
        chat: held_by("conversation-a"),
        process: process.into(),
        turn: turn.map(str::to_owned),
        at_ms,
        owed: false,
    }
}

/// Two terminals show one session (#786): each tells of its failures, dated
/// apart, and each failure is told once however close the next one is.
#[test]
fn a_failure_two_terminals_show_is_told_once_and_two_failures_twice() {
    let mut transitions = Transitions::default();
    let mut told = |process: &str, turn: Option<&str>, began: i64, at_ms: i64| {
        let failure = failure(process, turn, at_ms);
        transitions.failure(failure, Some(began)).is_some()
    };
    assert!(told("a", Some("t1"), 1_000, 1_005));
    assert!(!told("b", Some("t1"), 1_006, 1_009), "the other terminal's");
    assert!(told("b", Some("t2"), 1_010, 1_012), "the next failure");
    assert!(!told("a", Some("t2"), 1_011, 1_013));
    // A harness that names no turns.
    assert!(told("c", None, 2_000, 2_010));
    assert!(!told("c", None, 2_000, 2_010));
    assert!(told("c", None, 2_011, 2_020));
    // One that names turns by their prompt: one that began since is another.
    assert!(told("d", Some("p"), 3_000, 3_010));
    assert!(!told("d", Some("p"), 3_000, 3_015), "its record rewritten");
    assert!(told("d", Some("p"), 3_020, 3_030));
    // Another chat's turn may have the same id.
    let elsewhere = Failure {
        chat: held_by("conversation-b"),
        ..failure("e", Some("t1"), 1_005)
    };
    assert_eq!(transitions.failure(elsewhere, None), Some(false));
}

/// The next worker tells no failure again, but to managers still waiting for
/// it, and its chat has its note then too.
#[test]
fn a_failure_told_before_a_restart_leaves_no_second_note() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let next = |relaying: &[&str], turn: &str, at_ms: i64| {
        let mut last = Transitions::default();
        last.observe(&listing(&[("a", "running", false, "")]), start);
        let told = failure("b", Some("t1"), now_ms - 1_000);
        assert_eq!(last.failure(told, None), Some(false));
        let relaying = relaying.iter().map(|process| process.to_string()).collect();
        let kept = serde_json::to_vec(&last.kept(&relaying, now_ms)).unwrap();
        let kept = serde_json::from_slice(&kept).unwrap();
        let mut next = Transitions::resumed(Some(kept), now_ms);
        next.failed_now.insert("a".into(), (turn.into(), at_ms));
        let mut shown = listing(&[("a", "input", false, "Agent error")]);
        shown[0]["updated_ms"] = at_ms.into();
        next.observe(&shown, start);
        let due = next.due(start + HOLD);
        due.iter().map(|alert| alert.noted).collect::<Vec<_>>()
    };
    assert!(next(&[], "t1", now_ms - 990).is_empty());
    assert_eq!(next(&[], "t2", now_ms - 990), [false], "another failure");
    assert_eq!(next(&["a"], "t1", now_ms - 990), [true], "to its managers");
}

#[test]
fn headless_continuation_backoff_emits_no_finished_alert_and_exhaustion_alerts_error() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let at = |state: &str, detail: &str, at_ms: i64| {
        let mut agents = listing(&[("a", state, false, "")]);
        agents[0]["detail"] = detail.into();
        agents[0]["updated_ms"] = at_ms.into();
        agents
    };
    transitions.observe(&at("running", "claude-native-running", 1_000), start);
    // Across 5s, 30s, and 2m backoff pauses, the keeper stays running: no "finished" alert.
    for secs in [6, 40, 165] {
        let now = start + Duration::from_secs(secs);
        transitions.observe(&at("running", "claude-native-running", 1_000), now);
        assert!(transitions.due(now + HOLD).is_empty());
    }
    // Exhausted retries settle to idle with "Agent error": alerts Error, not Completed.
    let end = start + Duration::from_secs(170);
    transitions.observe(&at("idle", "Agent error", 171_000), end);
    assert_eq!(
        kinds(transitions.due(end + HOLD)),
        [("a".to_owned(), Activity::Error as u8)]
    );

    // An owner-stopped turn settles to idle with "claude-native-idle", never Activity::Error.
    let next = end + HOLD * 2;
    transitions.observe(&at("running", "claude-native-running", 200_000), next);
    transitions.observe(&at("idle", "claude-native-idle", 205_000), next);
    let after_stop = kinds(transitions.due(next + HOLD));
    assert!(
        after_stop
            .iter()
            .all(|(_, kind)| *kind != Activity::Error as u8),
        "stopped turn must not alert Error: {after_stop:?}"
    );
}

/// An agent that starts and asks before any listing shows it idle still
/// alerts, though other listings came between; one asking since before the
/// first listing, or first seen idle, does not.
#[test]
fn an_agent_first_listed_asking_alerts() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let at = |agents: &[(&str, &str, bool, &str)], updated_ms: i64| {
        let mut agents = listing(agents);
        for agent in &mut agents {
            agent["updated_ms"] = updated_ms.into();
        }
        agents
    };
    let mut transitions = Transitions::default();
    transitions.observe(&at(&[("old", "input", true, "")], now_ms - 9_000), start);
    // That first listing was taken a while ago.
    transitions.baseline_ms = now_ms - 5_000;
    transitions.observe(&at(&[("old", "input", true, "")], now_ms - 9_000), start);
    transitions.observe(
        &at(
            &[
                ("old", "input", true, ""),
                ("new", "input", true, ""),
                ("ready", "idle", false, ""),
            ],
            now_ms - 1_000,
        ),
        start,
    );
    transitions.observe(
        &at(&[("stale", "approval", false, "")], now_ms - 6_000),
        start,
    );
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("new".to_owned(), Activity::Input as u8)]
    );
}

#[test]
fn observed_questions_approvals_and_flickers() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(
        &listing(&[
            ("a", "running", false, ""),
            ("b", "running", false, ""),
            ("c", "running", false, ""),
            ("d", "running", false, ""),
        ]),
        start,
    );
    transitions.observe(
        &listing(&[
            ("a", "input", true, ""),
            ("b", "approval", false, ""),
            ("c", "idle", false, ""),
            ("d", "idle", false, "Interrupted"),
        ]),
        start,
    );
    transitions.observe(
        &listing(&[
            ("a", "input", true, ""),
            ("b", "approval", false, ""),
            ("c", "running", false, ""),
            ("d", "idle", false, ""),
        ]),
        start,
    );
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [
            ("a".to_owned(), Activity::Input as u8),
            ("b".to_owned(), Activity::Approval as u8)
        ],
        "c resumed within the hold and d was interrupted"
    );
    let mut codex = listing(&[("e", "running", false, "")]);
    codex[0]["provider"] = "agy".into();
    transitions.observe(&codex, start);
    codex[0]["state"] = "idle".into();
    transitions.observe(&codex, start);
    assert!(
        transitions.pending.is_empty(),
        "only launchable providers alert"
    );
}

#[test]
fn hud_notices_name_the_agent_and_project_and_keep_all_it_said() {
    vendetta_layers_testing::serve();
    let notice = hud_notice(
        "fixture",
        Activity::Completed,
        ("✳ Fix the build", "vendetta", "%12"),
        false,
        "## Done\n\n**Fixed** the `alert` path.\u{202e}\n- one",
    )
    .unwrap();
    assert_eq!(
        notice,
        vendetta_protocol::rpc::plugins::Notification {
            agent: "Fix the build".into(),
            project: "vendetta".into(),
            pane: "%12".into(),
            provider: "Fixture".into(),
            event: "finished".into(),
            text: "## Done\n\n**Fixed** the `alert` path.\n- one".into(),
            ..Default::default()
        }
    );
    let master = hud_notice(
        "fixture",
        Activity::Approval,
        ("stale task", "home", ""),
        true,
        "x",
    )
    .unwrap();
    assert_eq!(
        (master.agent.as_str(), master.event.as_str()),
        ("Master", "needs approval")
    );
    // Untitled, it is named by its provider; very long text is cut.
    let long = hud_notice(
        "fixture",
        Activity::Input,
        ("", "p", ""),
        false,
        &"word ".repeat(1000),
    )
    .unwrap();
    assert_eq!(long.agent, "Fixture");
    assert_eq!(long.text.chars().count(), HUD_CHARS + 1);
    assert!(hud_notice("agy", Activity::Completed, ("t", "p", ""), false, "x").is_none());
    assert_eq!(asked("bridged-native-idle"), "");
    assert_eq!(asked("Fix the -native- parser"), "Fix the -native- parser");
    assert_eq!(
        asked("Permission: exec_command"),
        "Permission: exec_command"
    );
}

#[test]
fn finished_alerts_show_the_reply_as_plain_text() {
    vendetta_layers_testing::serve();
    assert_eq!(
        excerpt("## Done\n\n**Fixed** the `alert` path.\u{202e}\n- one\n- two"),
        "Done Fixed the alert path. - one - two"
    );
    assert_eq!(
        excerpt("Clips:\n\n| Clip | Length |\n|---|:---:|\n| 1 | 0:04 |\n\n---\nDone"),
        "Clips: Clip · Length · 1 · 0:04 Done"
    );
    let long = excerpt(&"word ".repeat(200));
    assert_eq!(long.chars().count(), REPLY_CHARS + 1);
    assert!(long.ends_with('…'));
    let settings = Settings {
        include_title: true,
        include_reply: true,
        ..Settings::default()
    };
    let finished = Message::from_parts(
        "fixture",
        Activity::Completed,
        "Refactor",
        "k",
        Some("All set."),
        false,
        &settings,
    )
    .unwrap();
    assert_eq!(
        (finished.title.as_str(), finished.body.as_str()),
        ("Refactor", "All set.")
    );
    let asked = Message::from_parts(
        "fixture",
        Activity::Input,
        "Refactor",
        "k",
        Some("All set."),
        false,
        &settings,
    )
    .unwrap();
    assert_eq!(asked.title, "Refactor · needs input");
    assert!(
        !asked.body.contains("All set."),
        "only finished turns carry a reply"
    );
    let master = Message::from_parts(
        "fixture",
        Activity::Completed,
        "✳ Daily Kubernetes cluster health check",
        "k",
        Some("I started a new agent."),
        true,
        &settings,
    )
    .unwrap();
    assert_eq!(master.title, "Master");
    assert_eq!(
        master.body, "I started a new agent.",
        "never Master's stale title"
    );
}

#[test]
fn a_tapped_alert_opens_its_own_agent_never_its_sessions_copy_elsewhere() {
    use vendetta_protocol::reference::{conversation_hash, names_here, place_hash};
    vendetta_layers_testing::serve();
    let (_dir, instance) = crate::world::worker::folders("alerts");
    let key = "vendetta:conversation:v1/7:fixture/12:019a-session";
    let boxed = vendetta_protocol::sandbox_key("shop", key).unwrap();
    let (own, other) = ("90f3161ee73892d5", "55e5406ca6170074");
    let away = vendetta_protocol::worker_key(other, key).unwrap();
    let mut event = entry(Some(Activity::Completed), 1001);
    event.session_id = "019a-session".into();
    let told = |joined: Option<&str>| {
        let hash = instance
            .run(|| {
                let folder = vendetta_base::enrollment::directory();
                std::fs::create_dir_all(&folder).unwrap();
                let file = folder.join("enrollment.json");
                match joined {
                    Some(id) => std::fs::write(
                        file,
                        serde_json::json!({"worker_id": id, "token": "t"}).to_string(),
                    )
                    .unwrap(),
                    None => drop(std::fs::remove_file(file)),
                }
                Message::from_entry(&event, None, &Settings::default())
            })
            .unwrap()
            .chat
            .unwrap();
        assert_eq!(hash, place_hash(key, joined));
        assert_ne!(hash, conversation_hash(key), "{joined:?}");
        assert!(names_here(key, joined, &hash), "{joined:?}");
        for copy in [&boxed, &away] {
            assert!(!names_here(copy, joined, &hash), "{joined:?} {copy}");
        }
        hash
    };
    let alone = told(None);
    let joined = told(Some(own));
    assert_eq!(told(None), alone, "left");
    // On another worker of the fleet, it is this one's agent, not its own.
    let here = vendetta_protocol::worker_key(own, key).unwrap();
    assert!(names_here(&here, Some(other), &joined));
    assert!(!names_here(key, Some(other), &joined));
}

#[test]
fn app_links_name_the_conversation_by_hash_alone() {
    vendetta_layers_testing::serve();
    let mut event = entry(Some(Activity::Completed), 1001);
    event.session_id = "019a-session".into();
    let chat = Message::from_entry(&event, None, &Settings::default())
        .unwrap()
        .chat
        .unwrap();
    assert_eq!(chat.len(), 32);
    assert!(
        chat.bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    assert_eq!(
        chat,
        vendetta_protocol::reference::place_hash(
            "vendetta:conversation:v1/7:fixture/12:019a-session",
            None
        )
    );
    event.pid += 1;
    assert_eq!(
        Message::from_entry(&event, None, &Settings::default())
            .unwrap()
            .chat,
        Some(chat),
        "a conversation keeps its link across processes"
    );
}

#[test]
fn startup_ids_from_start_pass_the_check_in_run() {
    for _ in 0..64 {
        let id = vendetta_protocol_rt::process::uuid().unwrap();
        assert!(valid_id(&id), "{id}");
    }
    for bad in [
        "",
        "0123456789abcdef0123456789abcdef",
        "0123456789ABCDEF-0123-4567-89ab-0123456789ab",
        "01234567-89AB-4def-8123-456789abcdef",
        "01234567-89ab-4def-8123-456789abcdef-",
        "01234567-89ab-4def-8123-456789abcdeg",
        "../../../../-89ab-4def-8123-456789abcdef",
    ] {
        assert!(!valid_id(bad), "{bad}");
    }
}

#[test]
fn an_agent_at_its_usage_limit_alerts_once_saying_when_it_resets() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let detail = "Usage limit reached · resets 17:50";
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    transitions.observe(&listing(&[("a", "limited", false, detail)]), start);
    transitions.observe(&listing(&[("a", "limited", false, detail)]), start);
    let due = transitions.due(start + HOLD);
    assert_eq!(
        kinds(due.clone()),
        [("a".to_owned(), Activity::Limited as u8)]
    );
    // Its reset reads idle: no turn finished, so nothing more is told.
    transitions.observe(
        &listing(&[("a", "idle", false, "Usage limit reset")]),
        start + HOLD,
    );
    assert!(transitions.due(start + HOLD * 3).is_empty());
    // The owner's push names it and says when, its words being no private text.
    let message = Message::from_parts(
        "fixture",
        Activity::Limited,
        "Refactor",
        "conversation-a",
        Some(detail),
        false,
        &Settings {
            include_title: true,
            ..Settings::default()
        },
    )
    .unwrap();
    assert_eq!(message.title, "Refactor · hit its usage limit");
    assert_eq!(message.body, detail);
}

#[test]
fn a_turn_that_ends_with_background_work_alerts_its_managers_at_once_and_the_owner_once_it_ends() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let with_work = |jobs: Option<u64>| {
        let mut agents = listing(&[(
            "a",
            if jobs.is_some() { "running" } else { "idle" },
            false,
            "",
        )]);
        if let Some(jobs) = jobs {
            agents[0]["background"] = serde_json::json!({"jobs": jobs, "since_ms": 1});
        }
        agents
    };
    transitions.observe(&listing(&[("a", "idle", false, "")]), start);
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    // Its turn ends with three jobs left running: a finished turn, with them.
    transitions.observe(&with_work(Some(3)), start);
    let due = transitions.due(start + HOLD);
    assert_eq!(
        due.iter()
            .map(|alert| (alert.activity as u8, alert.background))
            .collect::<Vec<_>>(),
        [(Activity::Completed as u8, 3)]
    );
    // Still running them: nothing more, and nothing held back.
    transitions.observe(&with_work(Some(2)), start + HOLD);
    assert!(transitions.due(start + HOLD * 2).is_empty());
    // They end: the turn's end as ever, for the owner, at once.
    transitions.observe(&with_work(None), start + HOLD * 2);
    let due = transitions.due(start + HOLD * 3);
    assert_eq!(
        due.iter()
            .map(|alert| (alert.activity as u8, alert.background))
            .collect::<Vec<_>>(),
        [(Activity::Completed as u8, 0)]
    );
}

/// #262: an owner's mute of a sandbox agent in no host team is the sandbox's, so the host's
/// mutes never hold it. The host takes it from the listing (`listed`) for the sandbox's
/// activity entries. A host agent's listing says nothing the host's mutes do not.
#[test]
fn a_sandbox_agent_its_sandbox_mutes_alerts_as_muted_on_the_host() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let inner = vendetta_protocol::process_key("boot", "fixture", 7, "11");
    let sandboxed = vendetta_protocol::sandbox_key("groceries", &inner).unwrap();
    let listed = |state: &str, muted: bool| {
        let mut agents = listing(&[(&sandboxed, state, false, ""), ("host", state, false, "")]);
        for agent in &mut agents {
            agent["muted"] = serde_json::json!(muted);
        }
        agents
    };
    let mut transitions = Transitions::default();
    transitions.observe(&listed("running", true), start);
    transitions.observe(&listed("idle", true), start);
    let due = transitions.due(start + HOLD);
    assert!(due.iter().all(|alert| !alert.muted), "{:?}", kinds(due));
    assert!(transitions.listed[&sandboxed].muted);
    assert!(!transitions.listed["host"].muted);
    // Unmuted in the sandbox: its entries alert again.
    transitions.observe(&listed("running", false), start + HOLD);
    transitions.observe(&listed("idle", false), start + HOLD);
    assert!(!transitions.listed[&sandboxed].muted);
}

/// #379: a sandbox's agent is told from the sandbox's activity feed alone. Told from the
/// host's listing too, its manager heard each turn twice, once under each project name.
#[test]
fn a_sandbox_agent_listed_here_is_told_by_its_activity_feed_only() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let inner = vendetta_protocol::process_key("boot", "fixture", 7, "11");
    let sandboxed = vendetta_protocol::sandbox_key("home", &inner).unwrap();
    let mut transitions = Transitions::default();
    for state in ["running", "idle"] {
        transitions.observe(
            &listing(&[(&sandboxed, state, false, ""), ("host", state, false, "")]),
            start,
        );
    }
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("host".to_owned(), Activity::Completed as u8)]
    );
    assert!(transitions.listed.contains_key(&sandboxed));
}

#[test]
fn another_workers_agent_listed_here_is_told_by_its_own_worker_only() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let boot = vendetta_ui_common::process::boot_id();
    let wrap = |inner: &str| vendetta_protocol::worker_key("00112233aabbccdd", inner).unwrap();
    let process = wrap(&vendetta_protocol::process_key(boot, "fixture", 1, "1"));
    let theirs = wrap(&vendetta_protocol::conversation_key(
        boot, "fixture", 1, "1", "s",
    ));
    let listed = |state: &str| {
        let mut agents = listing(&[("a", state, false, ""), ("b", state, false, "")]);
        agents[0]["process_key"] = serde_json::json!(process);
        agents[0]["conversation_key"] = serde_json::json!(theirs);
        agents
    };
    transitions.observe(&listed("running"), start);
    transitions.observe(&listed("idle"), start);
    assert_eq!(
        kinds(transitions.due(start + HOLD)),
        [("b".to_owned(), Activity::Completed as u8)]
    );
}

/// What the worker's loop does with config.toml as it changes, on its real
/// plugin supervisor: tests/config_reload.py's checks, short of restarting
/// the process.
#[test]
fn a_reload_applies_a_valid_file_keeps_the_last_good_one_and_asks_a_restart_for_a_socket() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let runs = directory.path().join("runs");
    let source = |one: bool, setting: u32, socket: &str, extra: &str| {
        let mut text = format!(
            "{extra}[plugins.terminal-tmux]\nenabled = false\nsocket = \"{}\"\n",
            directory.path().join(socket).display()
        );
        for (name, enabled, value) in [("one", one, setting), ("two", true, 1)] {
            text += &format!(
                "[plugins.{name}]\ncommand = ['/bin/sh', '-c', 'echo $0 >> {}; cat >/dev/null', '{name}']\n\
                 enabled = {enabled}\nsetting = {value}\n",
                runs.display()
            );
        }
        text
    };
    let save = |text: &str| {
        let temporary = directory.path().join(".config.toml.swp");
        fs::write(&temporary, text).unwrap();
        fs::rename(&temporary, &path).unwrap();
    };
    let count = |plugin: &str| {
        fs::read_to_string(&runs)
            .unwrap_or_default()
            .lines()
            .filter(|line| *line == plugin)
            .count()
    };
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    save(&source(true, 1, "tmux.sock", ""));
    let mut current = crate::worker::config_reload::Loaded::read(&path).unwrap();
    let mut supervisor = Supervisor::start(
        &current.config.plugins,
        &current.raw,
        &directory.path().join("control.sock"),
        Some(&path),
        &vendetta_plugins::Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    wait("the plugins did not start", &|| {
        count("one") == 1 && count("two") == 1
    });

    // The same file is no change.
    let same = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert_eq!(same.answer().summary, "Config unchanged");

    // Off stops it, on starts it, and the other runs on.
    save(&source(false, 1, "tmux.sock", ""));
    let off = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert_eq!(off.plugins.stopped, ["one"]);
    save(&source(true, 1, "tmux.sock", ""));
    let on = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert_eq!(on.plugins.started, ["one"]);
    wait("plugin one did not start again", &|| count("one") == 2);

    // One table changed: that plugin alone restarts, as `config reload` says.
    save(&source(true, 2, "tmux.sock", ""));
    let changed = reload(&path, &mut current, Some(&mut supervisor))
        .unwrap()
        .answer();
    assert_eq!(changed.restarted, ["one"]);
    assert!(
        changed.summary.contains("restarted one"),
        "{}",
        changed.summary
    );
    wait("plugin one did not restart", &|| count("one") == 3);

    // An invalid edit changes nothing and tells the owner why, on one line.
    save(&source(true, 3, "tmux.sock", "icons = 1\n"));
    let invalid = reload(&path, &mut current, Some(&mut supervisor)).unwrap_err();
    let text = crate::worker::config_reload::alert_text(&invalid);
    assert!(
        text.starts_with("config.toml was not applied") && text.contains("icons"),
        "{text}"
    );
    assert_eq!(
        current.raw["plugins"]["one"]["setting"].as_integer(),
        Some(2)
    );
    // Fixed, it applies as one change.
    save(&source(true, 14, "tmux.sock", ""));
    let fixed = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert_eq!(fixed.plugins.restarted, ["one"]);
    wait("plugin one did not restart once", &|| count("one") == 4);

    // A socket change is the worker's to restart for, with no plugin touched here.
    save(&source(true, 14, "other.sock", ""));
    let socket = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert!(socket.restart.is_some(), "{socket:?}");
    assert!(
        socket.summary().ends_with("the worker restarts"),
        "{}",
        socket.summary()
    );
    assert_eq!(socket.plugins, vendetta_plugins::Changes::default());
    assert_eq!((count("one"), count("two")), (4, 1));
}

/// Its `[harnesses.ID]` alone changed: a harness plugin that has not declared
/// itself starts again at once, and any other is left be.
#[test]
fn a_changed_harness_table_asks_its_undeclared_plugin_again() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let runs = directory.path().join("runs");
    let save = |arguments: &str| {
        let mut text = format!(
            "[harnesses.codex]\nargs = [{arguments}]\n[plugins.terminal-tmux]\nenabled = false\nsocket = \"{}\"\n",
            directory.path().join("tmux.sock").display()
        );
        for name in ["harness-codex", "harness-omp"] {
            text += &format!(
                "[plugins.{name}]\ncommand = ['/bin/sh', '-c', 'echo $0 >> {}; cat >/dev/null', '{name}']\n",
                runs.display()
            );
        }
        fs::write(&path, text).unwrap();
    };
    let count = |plugin: &str| {
        let runs = fs::read_to_string(&runs).unwrap_or_default();
        runs.lines().filter(|line| *line == plugin).count()
    };
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    save("");
    let mut current = crate::worker::config_reload::Loaded::read(&path).unwrap();
    let mut supervisor = Supervisor::start(
        &current.config.plugins,
        &current.raw,
        &directory.path().join("control.sock"),
        Some(&path),
        &vendetta_plugins::Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    // Their programs were just installed: the pass that finds them asks for both.
    rescan(&current, &mut supervisor);
    wait("the undeclared harnesses were not asked for", &|| {
        count("harness-codex") == 1 && count("harness-omp") == 1
    });
    save("'-x'");
    let changed = reload(&path, &mut current, Some(&mut supervisor)).unwrap();
    assert_eq!(changed.plugins.restarted, ["harness-codex"]);
    wait("codex was not asked for again", &|| {
        count("harness-codex") == 2
    });
    assert_eq!(count("harness-omp"), 1);
}

#[test]
fn a_change_of_placement_rules_alone_bars_and_frees_a_plugin() {
    use vendetta_plugins::Grants as _;
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let plugin = "[plugins.pager]\ncommand = ['/bin/sh', '-c', 'cat >/dev/null']\n";
    let barred = "[[placement]]\nplugins = 'pager'\non = { worker = 'elsewhere' }\n";
    fs::write(&path, plugin).unwrap();
    let mut current = crate::worker::config_reload::Loaded::read(&path).unwrap();
    let mut supervisor = Supervisor::start(
        &current.config.plugins,
        &current.raw,
        &directory.path().join("control.sock"),
        Some(&path),
        &vendetta_plugins::Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    // Rules keep plugins off a joined worker.
    crate::worker::leases::enrolled(Some("00112233aabbccdd"));
    for (rules, placed) in [(barred, false), ("", true)] {
        fs::write(&path, format!("{plugin}{rules}")).unwrap();
        reload(&path, &mut current, Some(&mut supervisor)).unwrap();
        let grants = crate::worker::leases::Grants;
        assert_eq!(grants.placed("pager"), placed, "{rules:?}");
    }
}

/// A plugin declares its harness once, as it starts: when a reload drops the declaration
/// (its program off `PATH` for a moment) and the next wants it back, it starts again.
#[test]
fn a_running_plugin_whose_declaration_was_dropped_starts_again() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let runs = directory.path().join("runs");
    fs::write(
        &path,
        format!(
            "[plugins.terminal-tmux]\nenabled = false\nsocket = \"{}\"\n\
             [plugins.harness-codex]\ncommand = ['/bin/sh', '-c', 'echo run >> {}; cat >/dev/null']\n",
            directory.path().join("tmux.sock").display(),
            runs.display()
        ),
    )
    .unwrap();
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let harnesses = vendetta_protocol_rt::state_directory().join("harnesses");
    vendetta_protocol_rt::private_state_directory(&harnesses).unwrap();
    let kept = serde_json::json!({"v": 1, "plugin": "harness-codex", "declaration": {
        "id": "codex", "name": "Codex", "capabilities": [], "detect": {"names": ["codex"]},
        "icon": {"glyph": "C", "fallback": "Codex", "color": "#123456"},
    }});
    fs::write(harnesses.join("codex.json"), kept.to_string()).unwrap();
    let current = crate::worker::config_reload::Loaded::read(&path).unwrap();
    crate::plugins::configure_harnesses(&current.config);
    let undeclared = vendetta_agents::agents::harness_plugins::never_declared;
    assert!(undeclared().is_empty());
    let mut supervisor = Supervisor::start(
        &current.config.plugins,
        &current.raw,
        &directory.path().join("control.sock"),
        Some(&path),
        &vendetta_plugins::Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    vendetta_plugins::demand("harness-codex");
    wait("it did not start", &|| count() == 1);
    vendetta_agents::agents::harness_plugins::configure(&harnesses, &[], &[]);
    rescan(&current, &mut supervisor);
    assert_eq!(undeclared(), ["harness-codex"]);
    wait("it was not started again", &|| count() == 2);
}

/// `vendetta config reload` reaches the loop that watches the file, and its
/// answer comes back.
#[test]
fn an_asked_reload_reaches_the_watching_loop_and_returns_its_answer() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "").unwrap();
    let triggers = crate::worker::config_reload::start(path, Default::default()).unwrap();
    let asking = thread::spawn(crate::worker::config_reload::ask);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match triggers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(crate::worker::config_reload::Trigger::Asked(reply)) => {
                let outcome = crate::worker::config_reload::Outcome::default();
                reply.send(Ok(outcome.answer())).unwrap();
                break;
            }
            Ok(
                crate::worker::config_reload::Trigger::Changed
                | crate::worker::config_reload::Trigger::Rescan,
            ) => {}
            Err(error) => panic!("the ask never reached the loop: {error}"),
        }
    }
    assert_eq!(asking.join().unwrap().unwrap().summary, "Config unchanged");
}

#[test]
fn a_hook_record_without_a_title_is_named_as_the_agent_is_listed() {
    // agy's hook records carry no title: a turn's end named the member
    // "Untitled" though it was named at its create.
    vendetta_layers_testing::serve();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), Instant::now());
    let listed = transitions.listed.get("a");
    assert_eq!(shown_title("", "conversation-a", listed), "Refactor");
    assert_eq!(shown_title("Hooked", "conversation-a", None), "Hooked");
    // The owner's name over both.
    vendetta_agents::agents::names::set("conversation-a", "Implement #506").unwrap();
    assert_eq!(
        shown_title("Hooked", "conversation-a", listed),
        "Implement #506"
    );
}

/// agy's Stop at 14:10:24.3 as it started the two prompts queued behind its
/// turn, the joined prompt written at 14:10:24 (its transcript times to the
/// second): the turn's reply, from 14:10:04, is the one before that prompt.
#[test]
fn a_turn_ends_with_its_reply_though_the_next_prompt_came_as_it_ended() {
    let started = 1_797_250_200_500;
    let reply = 1_797_250_204_000;
    let prompt = 1_797_250_224_000;
    let ended = 1_797_250_224_300;
    assert_eq!(
        turn_reply(&[(true, 0), (false, reply)], ended, Some(started), true),
        Some(1)
    );
    assert_eq!(
        turn_reply(
            &[(false, reply), (true, prompt)],
            ended,
            Some(started),
            true
        ),
        Some(0)
    );
    assert_eq!(
        turn_reply(
            &[(false, reply), (true, prompt), (true, prompt + 500)],
            ended,
            Some(started),
            true,
        ),
        Some(0)
    );
    // When worker restarted mid-turn (`started_ms == None`), agy's queued prompt is still skipped.
    assert_eq!(
        turn_reply(&[(false, reply), (true, prompt)], ended, None, true),
        Some(0)
    );
    // Same-second reply and turn start (truncated transcript time): kept.
    assert_eq!(
        turn_reply(
            &[(false, 1_797_250_223_000), (true, prompt)],
            ended,
            Some(1_797_250_223_500),
            true,
        ),
        Some(0)
    );
    // A prompt from well before the turn ended was the turn's own: it ended
    // with no reply.
    assert_eq!(
        turn_reply(
            &[(false, reply), (true, reply + 1_000)],
            ended,
            Some(started),
            true,
        ),
        None
    );
    assert_eq!(
        turn_reply(&[(true, prompt)], ended, Some(started), true),
        None
    );
    assert_eq!(turn_reply(&[], ended, Some(started), true), None);
    // Read with no end, the newest entry decides.
    assert_eq!(
        turn_reply(&[(false, reply), (true, prompt)], i64::MAX, None, true),
        None
    );
}

#[test]
fn a_quick_turn_with_no_reply_never_repeats_the_previous_turns_reply() {
    let old_reply = 1_797_250_204_000;
    let prompt = 1_797_250_223_000;
    let ended = 1_797_250_224_300;
    // Other harnesses never write the next turn's prompt as the turn ends.
    assert_eq!(
        turn_reply(&[(false, old_reply), (true, prompt)], ended, None, false),
        None
    );
    // Even for agy, a quick turn that started at `prompt` never returns an
    // earlier turn's reply.
    assert_eq!(
        turn_reply(
            &[(false, old_reply), (true, prompt)],
            ended,
            Some(prompt + 100),
            true,
        ),
        None
    );
    // Even if the previous turn's reply was just one second before this turn started.
    assert_eq!(
        turn_reply(
            &[(false, prompt - 1_000), (true, prompt)],
            ended,
            Some(prompt + 500),
            true,
        ),
        None
    );
}

#[test]
fn scanner_tracks_turn_start_across_working_and_completed_hooks() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let journal = dir.path().join("hook-fixture-42-100.json");
    let mut scanner = Scanner::new(1000);
    let entries = vec![
        entry(Some(Activity::Working), 990),
        entry(Some(Activity::Completed), 995),
        entry(Some(Activity::Working), 1002),
        entry(Some(Activity::Working), 1004),
        entry(Some(Activity::Completed), 1006),
    ];
    fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
    let mut seen = Vec::new();
    scanner
        .scan_with(dir.path(), 1010, |entry, _, started| {
            seen.push((entry.activity.unwrap(), entry.updated_ms, started))
        })
        .unwrap();
    assert_eq!(seen, vec![(Activity::Completed, 1006, Some(1002))]);

    // A later turn without a Working hook gets None, not the earlier turn's start.
    let mut next = entries;
    next.push(entry(Some(Activity::Completed), 1012));
    fs::write(&journal, serde_json::to_vec(&next).unwrap()).unwrap();
    seen.clear();
    scanner
        .scan_with(dir.path(), 1015, |entry, _, started| {
            seen.push((entry.activity.unwrap(), entry.updated_ms, started))
        })
        .unwrap();
    assert_eq!(seen, vec![(Activity::Completed, 1012, None)]);
}

#[test]
fn a_quiet_reply_a_sandbox_recorded_alerts_the_owner_of_no_one() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let route = |quiet: bool| {
        let mut awaiting = Awaiting::default();
        router.route(
            Happened {
                process: "process".into(),
                key: "conversation".into(),
                provider: "fixture",
                activity: Activity::Completed,
                title: "Manager",
                project: "demo",
                master: false,
                pane: "",
                session: "",
                session_file: None,
                detail: "",
                updated_ms: 1,
                expiry: EXPIRY,
                turn_started_ms: None,
                background: 0,
                muted: false,
                quiet,
                noted: false,
                managers_only: false,
                next_started_ms: None,
            },
            &mut awaiting,
        );
        awaiting.held.len()
    };
    assert_eq!(route(false), 1, "a reply alerts");
    assert_eq!(
        route(true),
        0,
        "a quiet one, as its sandbox saw it, does not"
    );
}

#[test]
fn a_failed_turn_is_noted_in_its_chat_muted_or_not_but_a_sandboxs_is_not() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let told = |process: &str, key: &str, activity: Activity, detail: &str, muted: bool, noted| {
        let happened = Happened {
            process: process.into(),
            key: key.into(),
            provider: "fixture",
            activity,
            title: "Slides",
            project: "demo",
            master: false,
            pane: "",
            session: "",
            session_file: None,
            detail,
            updated_ms: 1,
            expiry: EXPIRY,
            turn_started_ms: None,
            background: 1,
            muted,
            quiet: false,
            noted,
            managers_only: false,
            next_started_ms: None,
        };
        // Work it left running holds back a finished turn's end, never a failure's.
        assert_eq!(happened.early(), activity == Activity::Completed);
        router.route(happened, &mut Awaiting::default());
        let listed = serde_json::to_value(vendetta_agents::agents::annotations::notes()).unwrap();
        let texts: Vec<String> = listed["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|note| note["conversation_key"] == key)
            .map(|note| note["text"].as_str().unwrap().to_owned())
            .collect();
        texts
    };
    let route = |process: &str, key: &str, activity: Activity, detail: &str, muted: bool| {
        told(process, key, activity, detail, muted, false)
    };
    let credit = "Agent error · the model's account is out of credit";
    let said = ["The agent's turn failed: the model's account is out of credit"];
    assert_eq!(route("p", "failed-a", Activity::Error, credit, false), said);
    assert_eq!(route("p", "failed-b", Activity::Error, credit, true), said);
    assert_eq!(
        route(
            "p",
            "failed-c",
            Activity::Error,
            "Agent error · needs attention",
            false
        ),
        ["The agent's turn failed with an error; its terminal says why"]
    );
    assert!(told("p", "failed-f", Activity::Error, credit, true, true).is_empty());
    assert!(route("p", "failed-d", Activity::Completed, "Turn complete", false).is_empty());
    let inner = vendetta_protocol::process_key("b", "fixture", 7, "1");
    let boxed = vendetta_protocol::sandbox_key("box", &inner).unwrap();
    assert!(route(&boxed, "failed-e", Activity::Error, credit, false).is_empty());
}

#[test]
fn a_quiet_turns_end_is_no_alert_and_the_next_question_or_approval_still_is() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let route = |activity: Activity, quiet: bool, awaiting: &mut Awaiting| {
        router.route(
            Happened {
                process: "process".into(),
                key: "conversation".into(),
                provider: "fixture",
                activity,
                title: "Manager",
                project: "demo",
                master: false,
                pane: "",
                session: "",
                session_file: None,
                detail: "",
                updated_ms: 1,
                expiry: EXPIRY,
                turn_started_ms: None,
                background: 0,
                muted: false,
                quiet,
                noted: false,
                managers_only: false,
                next_started_ms: None,
            },
            awaiting,
        )
    };
    let mut awaiting = Awaiting::default();
    // Its end says it alerted nobody, so the caller keeps no note of it that
    // would hold back what follows.
    assert!(!route(Activity::Completed, true, &mut awaiting));
    assert!(awaiting.held.is_empty());
    for next in [Activity::Approval, Activity::Input] {
        assert!(route(next, true, &mut awaiting), "{next:?}");
    }
    assert_eq!(awaiting.held.len(), 2, "both alert the owner");
}

/// A quiet turn's end an event told leaves a listing's showing of the same
/// end no alert, though its quiet mark is gone by then; a question after it
/// still alerts.
#[test]
fn a_listing_of_a_quiet_turns_end_an_event_told_is_no_alert_and_the_next_question_is() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let mut awaiting = Awaiting::default();
    let told = |at_ms: i64| Happened {
        process: "a".into(),
        key: "conversation-a".into(),
        provider: "fixture",
        activity: Activity::Completed,
        title: "Manager",
        project: "demo",
        master: false,
        pane: "",
        session: "",
        session_file: None,
        detail: "",
        updated_ms: at_ms,
        expiry: EXPIRY,
        turn_started_ms: None,
        background: 0,
        muted: false,
        quiet: true,
        noted: false,
        managers_only: false,
        next_started_ms: None,
    };
    let at = |state: &str, question: bool, at_ms: i64| {
        let mut agents = listing(&[("a", state, question, "")]);
        agents[0]["updated_ms"] = at_ms.into();
        agents
    };
    transitions.observe(&at("idle", false, 1_000), start);
    transitions.observe(&at("running", false, 2_000), start);
    assert!(!router.route(told(3_000), &mut awaiting));
    for (_, chat, at_ms) in awaiting.quiet_ended.drain(..) {
        transitions.quiet_ended(chat, start, at_ms);
    }
    // The listing shows the turn over with no quiet mark: its table was cleared.
    transitions.observe(&at("idle", false, 3_000), start);
    assert!(
        transitions.due(start + HOLD).is_empty(),
        "the same end is no alert"
    );
    transitions.observe(&at("input", true, 4_000), start + HOLD);
    assert_eq!(
        kinds(transitions.due(start + HOLD * 2)),
        [("a".to_owned(), Activity::Input as u8)]
    );
}

/// A quiet turn's told end holds back no later turn's: its start clears it,
/// and a quiet end with background work running records none.
#[test]
fn a_turn_after_a_quiet_ones_told_end_alerts_though_it_ends_within_the_repeat_window() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let mut awaiting = Awaiting::default();
    let told = |at_ms: i64, background: usize| Happened {
        process: "a".into(),
        key: "conversation-a".into(),
        provider: "fixture",
        activity: Activity::Completed,
        title: "Manager",
        project: "demo",
        master: false,
        pane: "",
        session: "",
        session_file: None,
        detail: "",
        updated_ms: at_ms,
        expiry: EXPIRY,
        turn_started_ms: None,
        background,
        muted: false,
        quiet: true,
        noted: false,
        managers_only: false,
        next_started_ms: None,
    };
    let at = |state: &str, started: i64, at_ms: i64| {
        let mut agents = listing(&[("a", state, false, "")]);
        agents[0]["updated_ms"] = at_ms.into();
        agents[0]["turn_started_ms"] = started.into();
        agents
    };
    transitions.observe(&at("idle", 0, 1_000), start);
    transitions.observe(&at("running", 2_000, 2_000), start);
    assert!(!router.route(told(3_000, 0), &mut awaiting));
    for (process, chat, at_ms) in awaiting.quiet_ended.drain(..) {
        transitions.ended(&process, Activity::Completed, at_ms);
        transitions.quiet_ended(chat, start, at_ms);
    }
    transitions.observe(&at("idle", 2_000, 3_000), start);
    // The owner's prompt starts the next turn, which ends five seconds on.
    transitions.observe(&at("running", 5_000, 5_000), start + HOLD);
    transitions.observe(&at("idle", 5_000, 8_000), start + HOLD);
    assert_eq!(
        turns_due(&mut transitions, start + HOLD * 3),
        [(8_000, false, None)],
        "the owner's turn alerts"
    );
    // A quiet end that left background work running notes nothing.
    assert!(!router.route(told(9_000, 1), &mut awaiting));
    assert!(awaiting.quiet_ended.is_empty());
}

/// A team update that waited for a manager's turn to end is sent right after:
/// the turn it starts is quiet, never the one before, nor when that one is
/// told only once the next runs.
#[test]
fn an_update_sent_as_a_managers_turn_ends_leaves_that_turn_no_quiet_one() {
    vendetta_layers_testing::serve();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: None,
        feed: None,
    };
    let base = chrono::Utc::now().timestamp_millis() - 10_000;
    let start = Instant::now();
    let mut transitions = Transitions::default();
    let mut observe = |agents: Vec<serde_json::Value>, at_ms: i64, now: Instant| {
        let mut agents = agents;
        relay::observe_quiet(&mut agents, base + at_ms);
        transitions.observe(&agents, now);
        let due = transitions.due(now + HOLD);
        let due = due.into_iter();
        due.map(|turn| (turn.updated_ms - base, turn.managers_only))
            .collect::<Vec<_>>()
    };
    let alerts = |ended: i64| {
        let mut awaiting = Awaiting::default();
        let happened = Happened {
            process: "a".into(),
            key: "conversation-a".into(),
            provider: "fixture",
            activity: Activity::Completed,
            title: "Manager",
            project: "demo",
            master: false,
            pane: "",
            session: "",
            session_file: None,
            detail: "",
            updated_ms: base + ended,
            expiry: EXPIRY,
            turn_started_ms: None,
            background: 0,
            muted: false,
            quiet: false,
            noted: false,
            managers_only: false,
            next_started_ms: None,
        };
        router.route(happened, &mut awaiting);
        awaiting.held.len()
    };
    observe(turn_at(Some(base + 1_000), 0), 1_100, start);
    // The turn's end is listed only after the update's mark, which says quiet.
    relay::begin_quiet("conversation-a", base + 3_400);
    let ended = observe(turn_at(None, base + 3_000), 3_450, start);
    assert_eq!(ended, [(3_000, false)]);
    assert_eq!(alerts(3_000), 1);
    // The update's own turn runs: the one before is still no quiet one.
    let now = start + HOLD;
    assert_eq!(observe(turn_at(Some(base + 3_500), 0), 3_600, now), []);
    assert_eq!(alerts(3_000), 1);
    // The next update waited for that one's end: both are quiet.
    relay::begin_quiet("conversation-a", base + 5_100);
    assert_eq!(observe(turn_at(None, base + 5_000), 5_200, now), []);
    assert_eq!(alerts(5_000), 0);
    observe(turn_at(Some(base + 5_300), 0), 5_400, now);
    assert_eq!(alerts(5_000), 0);
    assert_eq!(alerts(3_000), 1);
}

/// Agent `a`, whose turn ended at `ended`, running for `jobs` if any.
fn left_running(jobs: Option<u64>, ended: i64) -> Vec<serde_json::Value> {
    let state = if jobs.is_some() { "running" } else { "idle" };
    let mut agents = listing(&[("a", state, false, "")]);
    agents[0]["updated_ms"] = ended.into();
    if let Some(jobs) = jobs {
        agents[0]["background"] = serde_json::json!({"jobs": jobs, "since_ms": ended});
    }
    agents
}

/// Agent `a`, its turn begun at `began` while it runs, else ended at `ended`.
fn turn_at(began: Option<i64>, ended: i64) -> Vec<serde_json::Value> {
    let state = if began.is_some() { "running" } else { "idle" };
    let mut agents = listing(&[("a", state, false, "")]);
    agents[0]["updated_ms"] = began.unwrap_or(ended).into();
    agents[0]["turn_started_ms"] = began.into();
    agents
}

/// Each due turn's end, whether its managers alone hear it, and when the next began.
fn turns_due(transitions: &mut Transitions, now: Instant) -> Vec<(i64, bool, Option<i64>)> {
    let due = transitions.due(now);
    due.iter()
        .map(|turn| (turn.updated_ms, turn.managers_only, turn.next_started_ms))
        .collect()
}

#[test]
fn a_turn_soon_after_a_told_one_is_its_managers_alone_once() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&turn_at(Some(1_000), 0), start);
    transitions.observe(&turn_at(None, 2_000), start);
    assert_eq!(
        turns_due(&mut transitions, start + HOLD),
        [(2_000, false, None)]
    );
    // The next ends within the window, first with work left running.
    let now = start + HOLD;
    transitions.observe(&turn_at(Some(4_000), 0), now);
    transitions.observe(&left_running(Some(1), 5_000), now);
    let early = transitions.due(now + HOLD);
    assert_eq!(early.len(), 1);
    assert!(early[0].managers_only && early[0].background == 1);
    transitions.observe(&left_running(None, 5_000), now + HOLD);
    assert_eq!(
        turns_due(&mut transitions, now + HOLD * 2),
        [(5_000, true, None)]
    );
    // One its hook told, dated a little apart by the listing, is no other.
    let now = now + HOLD * 2;
    transitions.observe(&turn_at(Some(6_000), 0), now);
    transitions.ended("a", Activity::Completed, 7_000);
    transitions.alerted(held_by("conversation-a"), Activity::Completed, now, 7_000);
    transitions.observe(&turn_at(None, 7_100), now);
    assert_eq!(turns_due(&mut transitions, now + HOLD), []);
}

#[test]
fn a_turn_the_next_followed_at_once_is_its_managers_alone_and_a_resumed_one_nobodys() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&turn_at(Some(1_000), 0), start);
    transitions.observe(&turn_at(None, 2_000), start);
    // The same turn runs on: its beginning is the same.
    transitions.observe(&turn_at(Some(1_000), 0), start);
    assert_eq!(turns_due(&mut transitions, start + HOLD), []);
    // It ends, and the next begins within the hold.
    let now = start + HOLD;
    transitions.observe(&turn_at(None, 3_000), now);
    transitions.observe(&turn_at(Some(3_500), 0), now);
    assert_eq!(
        turns_due(&mut transitions, now + HOLD),
        [(3_000, true, Some(3_500))]
    );
    // That told nobody but them: the next alerts the owner.
    transitions.observe(&turn_at(None, 5_000), now + HOLD);
    // One more began and ended before it is due.
    transitions.observe(&turn_at(Some(6_000), 0), now + HOLD);
    transitions.observe(&turn_at(None, 7_000), now + HOLD);
    assert_eq!(
        turns_due(&mut transitions, now + HOLD * 2),
        [(5_000, false, Some(6_000)), (7_000, true, None)]
    );
}

fn owner_hears(due: &[Observed]) -> usize {
    let told = |alert: &&Observed| {
        alert.activity == Activity::Completed && alert.background == 0 && !alert.managers_only
    };
    due.iter().filter(told).count()
}

#[test]
fn a_server_that_stops_listening_for_a_while_ends_no_turn_anew() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    // Told once its server is known; long after, that rebuilds, twice.
    let mut now = start;
    let mut heard = Vec::new();
    for jobs in [Some(1), None, Some(1), None, Some(1), None] {
        now += REPEAT * 2;
        transitions.observe(&left_running(jobs, 1_000), now);
        heard.push(owner_hears(&transitions.due(now + HOLD)));
    }
    assert_eq!(heard, [0, 1, 0, 0, 0, 0]);
    // The next worker repeats it neither, whichever it finds first.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let kept = transitions.kept(&HashSet::new(), now_ms);
    for first in [None, Some(1)] {
        let mut next = Transitions::resumed(Some(kept.clone()), now_ms);
        for jobs in [first, Some(1), None] {
            next.observe(&left_running(jobs, 1_000), now);
            assert_eq!(owner_hears(&next.due(now + HOLD)), 0, "{first:?} {jobs:?}");
        }
    }
    // Its next turn is another, though no listing showed it running.
    transitions.observe(&left_running(Some(1), 2_000), now);
    transitions.observe(&left_running(None, 2_000), now);
    assert_eq!(owner_hears(&transitions.due(now + HOLD)), 1);
    // Its work's end wakes a turn that is over, and told, within the hold.
    now += REPEAT * 2;
    transitions.observe(&left_running(Some(1), 2_100), now);
    transitions.observe(&left_running(None, 2_100), now);
    transitions.ended("a", Activity::Completed, 2_900);
    assert_eq!(owner_hears(&transitions.due(now + HOLD)), 0);
    // An event that told an end, quiet or not, is as good as a listing's.
    transitions.ended("a", Activity::Completed, 3_000);
    now += REPEAT * 2;
    transitions.observe(&left_running(Some(1), 3_000), now);
    transitions.observe(&left_running(None, 3_000), now);
    assert_eq!(owner_hears(&transitions.due(now + HOLD)), 0);
}

#[test]
fn a_restart_before_a_turns_end_is_told_loses_none_and_repeats_none() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // The next worker's alerts for the owner and, early, for managers, as the
    // agent's server is known at once, or its work ends later.
    let after = |last: &Transitions, relaying: &HashSet<String>, listings: &[Option<u64>]| {
        last.kept(relaying, now_ms).save(dir.path()).unwrap();
        let mut next = Transitions::resumed(Kept::load(dir.path()), now_ms);
        let mut heard = (0, 0);
        for (jobs, at) in listings.iter().zip(1..) {
            let now = start + REPEAT * at;
            next.observe(&left_running(*jobs, 1_000), now);
            let due = next.due(now + HOLD);
            heard.0 += owner_hears(&due);
            heard.1 += due.iter().filter(|alert| alert.background > 0).count();
        }
        heard
    };
    let none = HashSet::new();
    let mut last = Transitions::default();
    last.observe(&listing(&[("a", "running", false, "")]), start);
    last.observe(&left_running(Some(1), 1_000), start);
    assert_eq!(last.due(start + HOLD).len(), 1, "its managers' early word");
    // Its verdict saved, or its job over, before the last worker's listing said so.
    assert_eq!(after(&last, &none, &[None]), (1, 0));
    assert_eq!(after(&last, &none, &[Some(1), None]), (1, 0));
    // That early word still held in the relay is given again.
    let relaying = HashSet::from(["a".to_owned()]);
    assert_eq!(after(&last, &relaying, &[Some(1), None]), (1, 1));
    // Within the hold.
    last.observe(&left_running(None, 1_000), start + HOLD);
    assert_eq!(after(&last, &none, &[None]), (1, 0));
    assert_eq!(owner_hears(&last.due(start + HOLD * 2)), 1);
    // Told: never again. In the relay's window, no manager took it yet.
    assert_eq!(after(&last, &none, &[None, Some(1), None]), (0, 0));
    assert_eq!(after(&last, &relaying, &[None, Some(1), None]), (1, 0));
}

#[test]
fn a_turn_that_ends_after_the_clock_was_set_back_is_told() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let hour = 60 * 60 * 1000;
    // Told an hour from now, as the clock then said.
    let mut transitions = Transitions::default();
    transitions.observe(&listing(&[("a", "running", false, "")]), start);
    transitions.observe(&left_running(None, now_ms + hour), start);
    assert_eq!(owner_hears(&transitions.due(start + HOLD)), 1);
    let kept = transitions.kept(&HashSet::new(), now_ms);
    let next = Transitions::resumed(Some(kept), now_ms);
    for mut transitions in [transitions, next] {
        let mut now = start;
        // That end is still told; the next one, dated before it, is news, once.
        for (ended, heard) in [(now_ms + hour, 0), (now_ms, 1), (now_ms, 0)] {
            now += REPEAT * 2;
            transitions.observe(&left_running(Some(1), ended), now);
            transitions.observe(&left_running(None, ended), now);
            assert_eq!(owner_hears(&transitions.due(now + HOLD)), heard, "{ended}");
        }
    }
}

#[test]
fn a_restart_repeats_no_event_its_hook_told_though_the_listing_dates_it_later() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let next = |state: &str, relaying: &[&str], listed_ms: i64| {
        let told = if state == "idle" {
            Activity::Completed
        } else {
            Activity::Approval
        };
        let mut last = Transitions::default();
        last.observe(&listing(&[("a", "running", false, "")]), start);
        // Its hook's event alerts at once; the listing's waits for the hold.
        last.alerted(held_by("conversation-a"), told, start, 10_000);
        let mut shown = listing(&[("a", state, false, "")]);
        shown[0]["updated_ms"] = listed_ms.into();
        last.observe(&shown, start);
        let relaying = relaying.iter().map(|process| process.to_string()).collect();
        let mut next = Transitions::resumed(Some(last.kept(&relaying, now_ms)), now_ms);
        next.observe(&shown, start);
        next.due(start + HOLD).len()
    };
    for state in ["idle", "approval"] {
        assert_eq!(next(state, &[], 10_040), 0, "{state}");
        assert_eq!(next(state, &[], 15_000), 1, "another {state}");
        assert_eq!(next(state, &["a"], 10_040), 1, "its managers wait: {state}");
    }
    // An approval right after the turn end that worker told is another event.
    let mut last = Transitions::default();
    let turn = [("running", false, 1_000), ("idle", false, 10_000)];
    assert_eq!(told_of(&mut last, &turn), [Activity::Completed]);
    last.observe(&waiting_at("running", false, 10_500), start);
    let mut next = Transitions::resumed(Some(last.kept(&HashSet::new(), now_ms)), now_ms);
    let asks = [("approval", false, 11_000)];
    assert_eq!(told_of(&mut next, &asks), [Activity::Approval]);
}

#[test]
fn a_state_folder_too_long_for_bridges_is_said_to_the_admin_and_never_to_a_person() {
    // As deep as a person's is, under the admin's.
    let unusable = |config: &str| {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("config/vendetta");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("config.toml"), config).unwrap();
        let instance = vendetta_instance::Instance::new("bridges");
        instance.remove_var("VENDETTA_CONFIG");
        instance.set_var("XDG_CONFIG_HOME", temp.path().join("config"));
        instance.set_var(
            "XDG_STATE_HOME",
            "/home/somebody/.local/state/vendetta/people/ana/state",
        );
        instance.run(|| bridges_unusable().unwrap().is_some())
    };
    assert!(unusable(""));
    assert!(!unusable(
        "[person]\nname = 'ana'\nadmin = 'admin'\nroot = '/r'\nlinks = '/l'\n"
    ));
}

/// A muted member's sign-in alerts the owner as its approval does; its question is its manager's.
/// One that never reported is told as of now, never of 1970.
#[test]
fn a_muted_members_sign_in_alerts_the_owner_and_its_question_does_not() {
    vendetta_layers_testing::serve();
    vendetta_agents::agents::teams::update(|teams| {
        teams.assign("sign-in-lead", &["sign-in-member".to_owned()])
    })
    .unwrap();
    let relay = Relay::start(std::path::PathBuf::from("/nonexistent")).unwrap();
    let settings = Settings::default();
    let router = Router {
        settings: &settings,
        master: None,
        control: None,
        relay: Some(&relay),
        feed: None,
    };
    let route = |process: &str, detail: &str| {
        let mut awaiting = Awaiting::default();
        let happened = Happened {
            process: process.into(),
            key: "sign-in-member".into(),
            provider: "fixture",
            activity: Activity::Input,
            title: "Spawn check",
            project: "demo",
            master: false,
            pane: "",
            session: "",
            session_file: None,
            detail,
            updated_ms: 0,
            expiry: EXPIRY,
            turn_started_ms: None,
            background: 0,
            muted: true,
            quiet: false,
            noted: false,
            managers_only: false,
            next_started_ms: None,
        };
        let told = chrono::Utc::now().timestamp_millis() - happened.at_ms();
        assert!((0..60_000).contains(&told), "{told}");
        assert!(router.route(happened, &mut awaiting));
        awaiting.held.len()
    };
    use vendetta_protocol::history::{SETUP, SIGN_IN};
    assert_eq!(route("a", SIGN_IN), 1);
    assert_eq!(route("b", SETUP), 1);
    assert_eq!(route("c", "Which branch?"), 0);
}

/// A sign-in alerts whatever its agent showed before: another question, nothing for a reading, or
/// no listing at all. One seen before is told once, over a restart too.
#[test]
fn a_sign_in_alerts_after_another_question_or_first_listed_and_once() {
    use vendetta_protocol::history::{SETUP, SIGN_IN};
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let shows = |state: &str, detail: &str| {
        let mut agents = listing(&[("a", state, state == "input", detail)]);
        agents[0]["updated_ms"] = 0.into();
        agents
    };
    let mut transitions = Transitions::default();
    transitions.observe(&[], start);
    let mut at = start;
    let mut told = |transitions: &mut Transitions, state: &str, detail: &str| {
        at += HOLD;
        transitions.observe(&shows(state, detail), at);
        let due = transitions.due(at + HOLD);
        due.into_iter()
            .map(|alert| alert.detail)
            .collect::<Vec<_>>()
    };
    let none: [&str; 0] = [];
    assert_eq!(told(&mut transitions, "input", SIGN_IN), [SIGN_IN]);
    assert_eq!(told(&mut transitions, "input", SETUP), none);
    assert_eq!(told(&mut transitions, "unknown", ""), none);
    assert_eq!(told(&mut transitions, "input", SIGN_IN), none);

    let mut transitions = Transitions::default();
    transitions.observe(&shows("idle", ""), start);
    assert_eq!(told(&mut transitions, "input", "Which?"), ["Which?"]);
    assert_eq!(told(&mut transitions, "input", SIGN_IN), [SIGN_IN]);

    let mut transitions = Transitions::default();
    transitions.observe(&shows("idle", ""), start);
    assert_eq!(told(&mut transitions, "input", "Which?"), ["Which?"]);
    assert_eq!(told(&mut transitions, "idle", ""), none);
    assert_eq!(told(&mut transitions, "input", SIGN_IN), [SIGN_IN]);

    let now_ms = chrono::Utc::now().timestamp_millis();
    let kept = transitions.kept(&HashSet::new(), now_ms);
    for first in ["input", "idle", "unknown"] {
        let mut next = Transitions::resumed(Some(kept.clone()), now_ms);
        let detail = if first == "input" { SIGN_IN } else { "" };
        assert_eq!(told(&mut next, first, detail), none);
        assert_eq!(told(&mut next, "input", SIGN_IN), none, "after {first}");
    }
    let untold = transitions.kept(&HashSet::from(["a".to_owned()]), now_ms);
    let mut next = Transitions::resumed(Some(untold), now_ms);
    assert_eq!(
        told(&mut next, "input", SIGN_IN),
        [SIGN_IN],
        "its managers wait"
    );
    let mut next = Transitions::resumed(
        Some(Kept {
            saved_ms: now_ms,
            ..Kept::default()
        }),
        now_ms,
    );
    assert_eq!(
        told(&mut next, "input", SIGN_IN),
        [SIGN_IN],
        "it came up during the restart"
    );
    let mut first = Transitions::default();
    assert_eq!(told(&mut first, "input", SIGN_IN), none, "a baseline");
}
