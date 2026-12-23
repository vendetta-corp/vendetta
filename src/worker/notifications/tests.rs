//! Tests for worker notification formatting and activity tracking.

use super::*;
use vendetta_agents::agents::discovery::State;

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
        events: Vec::new(),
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
    let mut scanner = Scanner::new(1000, None);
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
    let mut scanner = Scanner::new(1000, None);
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
    let mut restarted = Scanner::new(1004, None);
    assert!(restarted.accept(&entries[1], 1005).is_none());
}

/// `activity` of the conversation `session`, named by the id `event`.
fn named(session: &str, activity: Activity, event: &str, at: i64) -> Entry {
    let mut entry = entry(Some(activity), at);
    entry.session_id = session.into();
    entry.events = vec![event.into()];
    entry
}

#[test]
fn what_came_while_no_worker_ran_is_heard_at_the_first_scan() {
    use Activity::{Approval, Completed, Error, Input, Working};
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // The terminal went from `left` to `next`, which it exited in.
    let moved = [
        named("left", Completed, "told-before", 500),
        named("left", Completed, "end", 700),
        named("next", Input, "answered", 710),
        named("next", Error, "failure", 720),
        named("next", Approval, "waits", 730),
        entry(Some(Completed), 740),
        named("other", Input, "exited", 750),
        named("other", Activity::Stopped, "", 760),
        named("later", Working, "", 800),
        named("later", Completed, "after", 1001),
    ];
    let journal = dir.path().join("hook-codex-42-100.json");
    fs::write(&journal, serde_json::to_vec(&moved).unwrap()).unwrap();
    let heard = |scanner: &mut Scanner, now| {
        let mut heard = Vec::new();
        scanner
            .scan(dir.path(), now, |entry, remaining| {
                heard.push((entry.events.concat(), remaining));
            })
            .unwrap();
        heard
    };
    // Long ago, as the last worker may have stopped minutes before.
    let now = 1000 + EXPIRY.as_millis() as i64;
    let mut scanner = Scanner::new(1000, Some(600));
    assert_eq!(
        heard(&mut scanner, now),
        [
            ("end".into(), EXPIRY),
            ("failure".into(), EXPIRY),
            ("waits".into(), EXPIRY),
            ("after".into(), Duration::from_millis(1)),
        ]
    );
    // The journal grows: what it held before is no news.
    let mut grown = moved.to_vec();
    grown.push(named("later", Input, "new", now));
    fs::write(&journal, serde_json::to_vec(&grown).unwrap()).unwrap();
    assert_eq!(
        heard(&mut scanner, now + 100),
        [("new".into(), EXPIRY - Duration::from_millis(100))]
    );
    // With no worker a short while ago, nothing is replayed.
    assert_eq!(heard(&mut Scanner::new(1000, None), 1002).len(), 1);
}

#[test]
fn an_end_whose_background_work_only_serves_is_over_though_its_terminal_left() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let write = |pid: u32, start: &str, entries: &[Entry]| {
        let journal = dir.path().join(format!("hook-codex-{pid}-{start}.json"));
        fs::write(journal, serde_json::to_vec(entries).unwrap()).unwrap();
    };
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let end = |session: &str, work: usize| {
        let mut entry = named(session, Activity::Completed, session, 100);
        entry.boot = vendetta_ui_common::process::boot_id().into();
        (entry.pid, entry.process_start) = (pid, start.clone());
        entry.background = vec![serde_json::json!({"id": "job", "kind": "shell"}); work];
        entry
    };
    let mut gone = end("gone", 1);
    gone.process_start = "1".into();
    let entries = || {
        let ends = [
            ("woken", 1),
            ("serves", 1),
            ("runs", 2),
            ("shown", 1),
            ("done", 0),
        ];
        ends.map(|(session, work)| end(session, work)).to_vec()
    };
    write(pid, &start, &entries());
    write(pid, "1", &[gone]);
    let mut scanner = Scanner::new(50, None);
    let scan = |scanner: &mut Scanner| scanner.scan(dir.path(), 101, |_, _| {}).unwrap();
    scan(&mut scanner);
    // None from before this worker is told so late, but what it just missed, or the last one heard
    // of while its work still ran.
    let heard = |entry: &Entry| entry.session_id == "runs";
    for (missed_since, told) in [(None, 0), (Some(100), 1), (Some(99), 4)] {
        let mut late = Scanner::new(1000, missed_since);
        scan(&mut late);
        // The same journal goes on, with another conversation.
        let mut entries = entries();
        entries.push(named("next", Activity::Working, "", 1001));
        write(pid, &start, &entries);
        scan(&mut late);
        let over = late.over(|_| false, |_| 0, heard);
        assert_eq!(over.len(), told, "{missed_since:?}");
        write(pid, &start, &entries[..5]);
    }
    // Its next turn runs: that one's end is told.
    let mut entries = vec![
        end("woken", 1),
        end("serves", 1),
        end("runs", 2),
        end("shown", 1),
    ];
    let mut next = entries[0].clone();
    next.activity = Some(Activity::Working);
    entries.push(next);
    write(pid, &start, &entries);
    scan(&mut scanner);
    let mut over = |shown: &str| -> Vec<String> {
        let shows = |entry: &Entry| entry.session_id == shown;
        let over = scanner.over(shows, |entry| entry.background.len() - 1, |_| false);
        over.into_iter().map(|entry| entry.session_id).collect()
    };
    assert_eq!(over("shown"), ["serves"]);
    // Told once; and its terminal went on to another conversation.
    assert_eq!(over(""), ["shown"]);
    assert_eq!(over(""), Vec::<String>::new());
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
    assert!(transitions.running().keys().eq(["a"]));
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
    let kept = || Running {
        saved_ms: now_ms - 2_000,
        processes: ["a", &alive]
            .map(|process| {
                let chat = held_by(&format!("conversation-{process}"));
                (process.into(), ("running".into(), chat))
            })
            .into(),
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
        Some(Running {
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
    transitions.alerted(Some(held_by("conversation-a")), start + HOLD / 2, 0);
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
}

#[test]
fn a_terminal_that_goes_to_another_conversation_ends_no_turn_where_it_records_its_own() {
    use vendetta_layers_testing::{SELF_SHOWN, fixture};
    vendetta_layers_testing::serve();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let shown = |provider: &str, state: &str, conversation: &str, detail: &str| {
        let mut agents = listing(&[("a", state, false, detail)]);
        agents[0]["provider"] = provider.into();
        agents[0]["conversation_key"] = conversation.into();
        agents
    };
    // It ran one conversation and now shows `conversation`; `restarted`: the
    // worker was, meanwhile.
    let ends = |provider: &str, conversation: &str, detail: &str, restarted: bool| {
        let start = Instant::now();
        let mut transitions = Transitions::default();
        transitions.observe(&shown(provider, "running", "one", ""), start);
        if restarted {
            let kept = Running {
                saved_ms: now_ms,
                processes: transitions.running(),
            };
            let kept = serde_json::to_value(&kept).unwrap();
            transitions = Transitions::resumed(serde_json::from_value(kept).unwrap(), now_ms);
        }
        transitions.observe(&shown(provider, "unknown", "", ""), start);
        transitions.observe(&shown(provider, "input", conversation, detail), start);
        kinds(transitions.due(start + HOLD))
    };
    for (detail, activity) in [
        ("Turn complete", Activity::Completed),
        ("Agent error \u{b7} needs attention", Activity::Error),
        ("Ready for a prompt", Activity::Completed),
    ] {
        let told = vec![("a".to_owned(), activity as u8)];
        for restarted in [false, true] {
            assert_eq!(ends(SELF_SHOWN, "two", detail, restarted), []);
            assert_eq!(ends(SELF_SHOWN, "one", detail, restarted), told);
            assert_eq!(ends(fixture::ID, "two", detail, restarted), told);
        }
    }
}

#[test]
fn the_most_agents_at_work_fit_the_file_that_keeps_them() {
    vendetta_layers_testing::serve();
    let boot = "01234567-89ab-cdef-0123-456789abcdef";
    let agents: Vec<_> = (0..transitions::RUNNING_KEPT as u32 + 1)
        .map(|at| {
            let mut agent = listing(&[("a", "running", false, "")]).remove(0);
            let process =
                vendetta_protocol::process_key(boot, "claude", 4_000_000 + at, "1234567890");
            agent["process_key"] = process.into();
            agent["background"] = serde_json::json!({"jobs": 1});
            agent
        })
        .collect();
    let mut transitions = Transitions::default();
    transitions.observe(&agents, Instant::now());
    let kept = Running {
        saved_ms: chrono::Utc::now().timestamp_millis(),
        processes: transitions.running(),
    };
    assert_eq!(kept.processes.len(), transitions::RUNNING_KEPT);
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let paths = Paths::at(dir.path().join("notifications")).unwrap();
    paths.save(RUNNING_FILE, &kept).unwrap();
    let read: Running = paths.load(RUNNING_FILE).unwrap().unwrap();
    assert_eq!(read.processes, kept.processes);
}

#[test]
fn background_work_that_ends_while_no_worker_runs_is_told_by_the_next() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut works = listing(&[("a", "running", false, "")]);
    works[0]["background"] = serde_json::json!({"jobs": 1});
    let mut transitions = Transitions::default();
    transitions.observe(&works, start);
    let kept = Running {
        saved_ms: now_ms,
        processes: transitions.running(),
    };
    let kept = serde_json::to_value(&kept).unwrap();
    for (then, told) in [
        (listing(&[("a", "input", false, "Turn complete")]), 1),
        (works, 0),
    ] {
        let kept = serde_json::from_value(kept.clone()).unwrap();
        let mut transitions = Transitions::resumed(kept, now_ms);
        transitions.observe(&then, start);
        assert_eq!(transitions.due(start + HOLD).len(), told);
    }
}

#[test]
fn a_listed_event_its_harness_names_is_held_back_by_no_other_of_its_conversation() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    // One it left unnamed is its journal's to tell.
    for (events, held_back, told) in [
        (Some(vec!["frm_2".to_owned()]), true, 1),
        (Some(vec![]), true, 0),
        (Some(vec![]), false, 1),
        (None, false, 0),
    ] {
        let mut transitions = Transitions::default();
        transitions.events_now.insert("a".into(), events.clone());
        transitions.observe(&listing(&[("a", "running", false, "")]), start);
        transitions.observe(&listing(&[("a", "input", true, "")]), start);
        if held_back {
            transitions.alerted(Some(held_by("conversation-a")), start, 0);
        }
        let due = transitions.due(start + HOLD);
        assert_eq!(due.len(), told, "{events:?}");
        assert!(
            due.iter()
                .all(|alert| Some(&alert.events) == events.as_ref())
        );
    }
}

#[test]
fn work_that_goes_on_within_the_hold_is_not_over_where_its_end_has_a_name() {
    vendetta_layers_testing::serve();
    let start = Instant::now();
    let shown = |state: &str, jobs: Option<u32>| {
        let mut agents = listing(&[("a", state, false, "")]);
        if let Some(jobs) = jobs {
            agents[0]["background"] = serde_json::json!({"jobs": jobs, "since_ms": 1});
        }
        agents
    };
    // An unnamed end is told as it always was.
    for (events, backgrounds) in [(vec!["end".to_owned()], [2, 0]), (vec![], [0, 0])] {
        let mut transitions = Transitions::default();
        transitions.events_now.insert("a".into(), Some(events));
        transitions.observe(&shown("running", Some(1)), start);
        transitions.observe(&shown("input", None), start);
        transitions.observe(&shown("running", Some(2)), start);
        let mut told = transitions.due(start + HOLD);
        let later = start + HOLD + REPEAT;
        transitions.observe(&shown("input", None), later);
        told.extend(transitions.due(later + HOLD));
        let told: Vec<usize> = told.iter().map(|alert| alert.background).collect();
        assert_eq!(told, backgrounds);
    }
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
        transitions.alerted(Some(held_by(told)), start, 0);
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
    transitions.alerted(Some(held_by("conversation-a")), start + HOLD, 9_000);
    transitions.observe(&asking("idle", false, 9_010), start + HOLD);
    transitions.observe(&asking("input", true, 9_020), start + HOLD);
    assert!(transitions.due(start + HOLD * 2).is_empty());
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
    // Listed with another conversation by now: the record's own title.
    assert_eq!(shown_title("Hooked", "conversation-b", listed), "Hooked");
    assert_eq!(shown_title("", "conversation-b", listed), "");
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
    let mut scanner = Scanner::new(1000, None);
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
                events: &[],
                background: 0,
                muted: false,
                quiet,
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
    let awaiting = std::cell::RefCell::new(Awaiting::default());
    let named = [String::from("msg_1")];
    let events = |detail: &str| {
        if detail.contains("again") {
            &named[..]
        } else {
            &[]
        }
    };
    let route = |process: &str, key: &str, activity: Activity, detail: &str, muted: bool| {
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
            events: events(detail),
            background: 1,
            muted,
            quiet: false,
        };
        // Work it left running holds back a finished turn's end, never a failure's.
        assert_eq!(happened.early(), activity == Activity::Completed);
        router.route(happened, &mut awaiting.borrow_mut());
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
    assert!(route("p", "failed-d", Activity::Completed, "Turn complete", false).is_empty());
    // One its harness names is noted once, whichever terminals tell of it.
    for process in ["p", "q", "p"] {
        let detail = "Agent error \u{b7} shown again";
        let noted = route(process, "failed-f", Activity::Error, detail, false);
        assert_eq!(noted, ["The agent's turn failed: shown again"]);
    }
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
                events: &[],
                background: 0,
                muted: false,
                quiet,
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
        events: &[],
        background: 0,
        muted: false,
        quiet: true,
    };
    let at = |state: &str, question: bool, at_ms: i64| {
        let mut agents = listing(&[("a", state, question, "")]);
        agents[0]["updated_ms"] = at_ms.into();
        agents
    };
    transitions.observe(&at("idle", false, 1_000), start);
    transitions.observe(&at("running", false, 2_000), start);
    assert!(!router.route(told(3_000), &mut awaiting));
    for (chat, at_ms) in awaiting.quiet_ended.drain(..) {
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
        events: &[],
        background,
        muted: false,
        quiet: true,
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
    for (chat, at_ms) in awaiting.quiet_ended.drain(..) {
        transitions.quiet_ended(chat, start, at_ms);
    }
    transitions.observe(&at("idle", 2_000, 3_000), start);
    // The owner's prompt starts the next turn, which ends five seconds on.
    transitions.observe(&at("running", 5_000, 5_000), start + HOLD);
    transitions.observe(&at("idle", 5_000, 8_000), start + HOLD);
    assert_eq!(
        kinds(transitions.due(start + HOLD * 3)),
        [("a".to_owned(), Activity::Completed as u8)],
        "the owner's turn alerts"
    );
    // A quiet end that left background work running notes nothing.
    assert!(!router.route(told(9_000, 1), &mut awaiting));
    assert!(awaiting.quiet_ended.is_empty());
}
