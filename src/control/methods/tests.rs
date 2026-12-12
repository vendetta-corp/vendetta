use super::*;

#[test]
fn a_key_names_one_conversation_and_listings_say_whether_it_is_muted() {
    let entries = json!([
        {"process_key": "p1", "conversation_key": "c1"},
        {"process_key": "p2", "conversation_key": "c2"},
        {"process_key": "p2", "conversation_key": "c3"},
    ]);
    assert_eq!(conversation_of("p1", &entries).unwrap().unwrap(), "c1");
    assert_eq!(conversation_of("c3", &entries).unwrap().unwrap(), "c3");
    assert!(
        conversation_of("p2", &entries).unwrap().is_err(),
        "two conversations"
    );
    assert!(conversation_of("absent", &entries).is_none());
    let mut teams = vendetta_agents::agents::teams::Teams::default();
    teams.assign("c1", &["c2".to_owned()]).unwrap();
    let mutes = vendetta_agents::agents::mutes::Mutes::from(["p2".to_owned()]);
    let kept = vendetta_agents::agents::kept::Kept::from(["c1".to_owned()]);
    let mut member = json!({"process_key": "p2", "conversation_key": "c2"});
    place(&teams, &mutes, &kept, &mut member);
    assert_eq!(member["muted"], true);
    assert_eq!(member["kept"], false);
    assert_eq!(member["managers"], json!(["c1"]));
    let mut manager = json!({"process_key": "p1", "conversation_key": "c1"});
    place(&teams, &mutes, &kept, &mut manager);
    assert_eq!(manager["muted"], false);
    assert_eq!(manager["kept"], true);
    assert_eq!(manager["manager"], true);
}

#[test]
fn a_name_is_one_line_and_only_a_harness_naming_at_launch_takes_it_as_arguments() {
    vendetta_layers_testing::serve();
    use vendetta_layers_testing::BRIDGED;
    assert!(name_arguments("codex", None).unwrap().is_empty());
    // Named in the names store once it starts instead.
    assert!(
        name_arguments("fixture", Some("Gym refund"))
            .unwrap()
            .is_empty()
    );
    assert!(name_arguments("fixture", Some("two\nlines")).is_err());
    assert_eq!(
        name_arguments(vendetta_layers_testing::STRICT, Some("Gym refund")).unwrap(),
        ["--name", "Gym refund"]
    );
    let long = "x".repeat(MAX_AGENT_NAME + 1);
    for bad in ["", " padded", "two\nlines", long.as_str()] {
        assert!(name_arguments(BRIDGED, Some(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn idle_activity_revision_tracks_transcript_and_exact_conversation() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    fs::write(&path, b"session\n").unwrap();
    let mut identity = Identity {
        boot: "boot".into(),
        server: "/tmp/socket,1,2,boot".into(),
        pane: "%1".into(),
        pane_pid: 1,
        pane_start: "2".into(),
        pid: 3,
        start: "4".into(),
        provider: "fixture".parse().unwrap(),
        session_id: "conversation".into(),
        executable: "/bin/fixture".into(),
    };
    let first = idle_activity_key(&identity, &path).unwrap();
    // Reading/polling the transcript must not extend grace.
    fs::read(&path).unwrap();
    assert_eq!(first, idle_activity_key(&identity, &path).unwrap());
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
        .unwrap();
    assert_eq!(first, idle_activity_key(&identity, &path).unwrap());
    fs::write(&path, b"session\nuser turn\n").unwrap();
    let activity = idle_activity_key(&identity, &path).unwrap();
    assert_ne!(first, activity);
    identity.start = "5".into();
    assert_ne!(activity, idle_activity_key(&identity, &path).unwrap());
    identity.start = "4".into();
    identity.session_id = "another".into();
    assert_ne!(activity, idle_activity_key(&identity, &path).unwrap());
    assert!(idle_activity_key(&identity, dir.path()).is_err());
    assert!(idle_activity_key(&identity, &dir.path().join("missing")).is_err());
}

#[test]
fn idle_bookkeeping_records_are_not_activity() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let turn = "{\"type\":\"assistant\",\"timestamp\":\"2026-10-22T08:06:13Z\"}\n";
    fs::write(&path, turn).unwrap();
    let identity = Identity {
        boot: "boot".into(),
        server: String::new(),
        pane: "%1".into(),
        pane_pid: 1,
        pane_start: "2".into(),
        pid: 3,
        start: "4".into(),
        provider: vendetta_layers_testing::BRIDGED.parse().unwrap(),
        session_id: "conversation".into(),
        executable: "/bin/bridged-agent".into(),
    };
    let idle = idle_activity_key(&identity, &path).unwrap();
    // Idle, it appends untimed ledgers, titles, and latches.
    let ledger = "{\"type\":\"artifact-autoreact-ledger\",\"v\":1}\n";
    fs::write(&path, format!("{turn}{ledger}{ledger}")).unwrap();
    assert_eq!(idle, idle_activity_key(&identity, &path).unwrap());
    // A partly written record may be a turn.
    fs::write(&path, format!("{turn}{ledger}{{\"type\"")).unwrap();
    assert_ne!(idle, idle_activity_key(&identity, &path).unwrap());
    let next = "{\"type\":\"user\",\"timestamp\":\"2026-10-23T08:00:00Z\"}\n";
    fs::write(&path, format!("{turn}{ledger}{next}")).unwrap();
    assert_ne!(idle, idle_activity_key(&identity, &path).unwrap());
}

fn scan_at(at: std::time::Instant, server: &str) -> Arc<Scan> {
    Arc::new(Scan {
        at,
        server: server.into(),
        panes: Vec::new(),
        unplaced: Vec::new(),
        processes: Arc::new(HashMap::new()),
        generation: scan_generation(),
        launches: launch_generation(),
    })
}

#[test]
fn reads_reuse_the_workers_newest_scan_while_it_is_recent() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let shared = SharedScan::default();
    let mut reader = Control::new(host.clone()).sharing_scans(shared.clone());
    let mut watcher = Control::new(host).publishing_scans(shared.clone());
    let now = std::time::Instant::now() - std::time::Duration::from_millis(100);
    // An older scan never replaces a newer one.
    shared.offer(&scan_at(now, "new"));
    shared.offer(&scan_at(now - std::time::Duration::from_millis(50), "old"));
    assert_eq!(reader.recent_scan(recent_read()).unwrap().server, "new");
    // The watcher offers its scans but always scans afresh.
    assert!(watcher.recent_scan(recent_read()).is_none());
    // Inside a read's scope the scope's scan stays.
    reader.scope = Some(now);
    shared.offer(&scan_at(now + std::time::Duration::from_millis(1), "newer"));
    assert_eq!(reader.recent_scan(recent_read()).unwrap().server, "new");
    reader.scope = None;
    assert_eq!(reader.recent_scan(recent_read()).unwrap().server, "newer");
    // Forgetting refuses every scan taken before it.
    reader.forget_scan();
    assert!(reader.recent_scan(recent_read()).is_none());
    // Too old to reuse.
    let old = now - recent_read() - std::time::Duration::from_millis(10);
    let mut late = Control::new(
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap(),
    )
    .sharing_scans(SharedScan::default());
    late.shared.as_ref().unwrap().offer(&scan_at(old, "stale"));
    assert!(late.recent_scan(recent_read()).is_none());
    // A change to agents makes every earlier scan stale, however young.
    let mut fresh = Control::new(
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap(),
    )
    .sharing_scans(SharedScan::default());
    fresh
        .shared
        .as_ref()
        .unwrap()
        .offer(&scan_at(std::time::Instant::now(), "before"));
    assert_eq!(fresh.recent_scan(recent_read()).unwrap().server, "before");
    invalidate_scans();
    assert!(fresh.recent_scan(recent_read()).is_none());
}

#[test]
fn an_idle_connection_lets_go_of_its_scan_but_not_the_workers() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let shared = SharedScan::default();
    let mut reader = Control::new(host).sharing_scans(shared.clone());
    reader.recent = Some(scan_at(std::time::Instant::now(), "own"));
    assert!(reader.scanned_processes().is_some());
    reader.release_idle();
    assert!(reader.scanned_processes().is_none());
    // The worker's newest scan stays shared, and a read adopts it again.
    shared.offer(&scan_at(std::time::Instant::now(), "shared"));
    reader.release_idle();
    assert_eq!(reader.recent_scan(recent_read()).unwrap().server, "shared");
}

#[test]
fn the_coordinators_reads_list_on_a_scan_up_to_a_second_old_unless_a_launch_came_since() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        || vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let shared = SharedScan::default();
    let mut watcher = Control::new(host()).publishing_scans(shared.clone());
    let mut relayed = Control::new(host())
        .coordinator_link(true)
        .sharing_scans(shared.clone());
    let mut app = Control::new(host()).sharing_scans(shared.clone());
    // What the coordinator asks of an agent of this worker's: the listing
    // that names its handle, then the read.
    let read = |control: &mut Control| {
        let before = vendetta_protocol::process::opens();
        control
            .read(|control| control.call("list_agents", json!({})))
            .unwrap();
        vendetta_protocol::process::opens() - before
    };
    let first = read(&mut watcher);
    // A status record changed since the watcher's scan.
    invalidate_scans();
    let again = read(&mut app);
    let reused = read(&mut relayed);
    // What a read of an agent's progress, todos, or question added when it
    // found no current scan: the whole process table, for its pane's ancestry.
    let before = vendetta_protocol::process::opens();
    discovery::processes();
    let ancestry = vendetta_protocol::process::opens() - before;
    eprintln!(
        "/proc opens: first scan {first}, another connection's after a status change {again}, \
         an agent read's process table {ancestry}; relayed {reused}"
    );
    assert!(first > 0 && again > 0 && ancestry > 0);
    assert_eq!(reused, 0);
    // A launch through the worker: the relayed read lists it.
    agents_launched();
    assert!(read(&mut relayed) > 0);
    // Older than a second: not reused once anything changed.
    let old = |age: u64| {
        let mut control = Control::new(host())
            .coordinator_link(true)
            .sharing_scans(SharedScan::default());
        let at = std::time::Instant::now() - std::time::Duration::from_millis(age);
        control.shared.as_ref().unwrap().offer(&scan_at(at, "scan"));
        invalidate_scans();
        control.recent_scan(recent_read()).is_some()
    };
    assert!(old(500));
    assert!(!old(RELAYED_READ.as_millis() as u64 + 10));
}

fn plugin_control(supervised: bool) -> (tempfile::TempDir, Control) {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    (dir, Control::new(host).supervised(move || supervised))
}

#[test]
fn the_coordinators_link_is_no_sandboxes_link() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut control = Control::new(host).coordinator_link(true);
    assert!(control.coordinator_link && !control.sandbox_link);
    // Only a sandbox's host tells it which of its agents a project file declares.
    let refused = control
        .call("set_declared", json!({"keys": []}))
        .unwrap_err();
    assert!(
        refused.to_string().contains("only for this sandbox's host"),
        "{refused}"
    );
}

#[test]
fn a_prompt_to_a_sandbox_carries_the_origin_the_host_decided() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    for claim in [
        json!({"kind": "agent", "conversation_key": "someone"}),
        json!({"kind": "owner"}),
        json!({"kind": "worker"}),
    ] {
        assert!(
            control.origin_for_sandbox(Some(claim.clone())).is_err(),
            "{claim}"
        );
    }
    let schedule = control
        .origin_for_sandbox(Some(json!({"kind": "schedule", "name": "daily"})))
        .unwrap();
    assert_eq!(schedule["kind"], "schedule");
    assert_eq!(control.origin_for_sandbox(None).unwrap()["kind"], "owner");
}

#[test]
fn a_relayed_prompt_to_a_sandbox_keeps_the_origin_its_relay_decided() {
    vendetta_layers_testing::serve();
    // Over the coordinator's link, another worker decided who sent it, as
    // send_message takes it for this host's own agents: the owner's prompt,
    // relayed to a sandbox on a host, stays the owner's.
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut control = Control::new(host).coordinator_link(true);
    for claim in [json!({"kind": "owner"}), json!({"kind": "worker"})] {
        assert_eq!(
            control.origin_for_sandbox(Some(claim.clone())).unwrap(),
            claim
        );
    }
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut control = Control::new(host).sandbox_link(true);
    assert_eq!(
        control
            .origin_for_sandbox(Some(json!({"kind": "owner"})))
            .unwrap()["kind"],
        "owner"
    );
    // Anyone else still claims only a schedule or dictation.
    let (_dir, mut plain) = plugin_control(false);
    assert!(
        plain
            .origin_for_sandbox(Some(json!({"kind": "owner"})))
            .is_err()
    );
}

#[test]
fn only_a_schedule_or_dictation_says_it_sent_a_prompt_for_the_owner() {
    vendetta_layers_testing::serve();
    use vendetta_agents::agents::prompts::{Origin, OriginKind};
    assert!(claimed_origin(&Origin::of(OriginKind::Schedule, Some("daily".into()))).is_ok());
    assert!(claimed_origin(&Origin::of(OriginKind::Dictation, None)).is_ok());
    for kind in [
        OriginKind::Owner,
        OriginKind::Agent,
        OriginKind::Worker,
        OriginKind::Plugin,
    ] {
        assert!(claimed_origin(&Origin::of(kind, None)).is_err(), "{kind:?}");
    }
    let mut posing = Origin::of(OriginKind::Schedule, None);
    posing.conversation_key = Some("someone".into());
    assert!(claimed_origin(&posing).is_err());
    assert!(claimed_origin(&Origin::of(OriginKind::Schedule, Some("a\nb".into()))).is_err());
    // send_message refuses a false claim before anything is sent.
    let (_dir, mut control) = plugin_control(true);
    let error = control
        .call(
            "send_message",
            json!({"id":"agent-1","text":"hi","origin":{"kind":"worker"}}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("origin"), "{error:#}");
}

#[test]
fn a_plugin_prompts_under_its_label_and_the_origin_ends_with_the_send() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    // No such agent: nothing is sent, and the plugin's name goes with the call.
    let _ = control.send_as_plugin("agent-1", "hi", "Changes", true);
    assert!(control.sending_as.is_none());
    control.sending_as = Some(vendetta_agents::agents::prompts::Origin::of(
        vendetta_agents::agents::prompts::OriginKind::Plugin,
        Some("Changes".into()),
    ));
    assert_eq!(
        control.origin_for_sandbox(None).unwrap(),
        json!({"kind": "plugin", "name": "Changes"})
    );
}

#[test]
fn a_prompt_record_names_its_conversation_hash_and_origin() {
    vendetta_layers_testing::serve();
    let (_dir, control) = plugin_control(true);
    let prompts = std::sync::Arc::new(std::sync::Mutex::new(
        vendetta_agents::agents::prompts::Prompts::default(),
    ));
    let mut control = control.prompts(prompts.clone());
    let hash = vendetta_protocol::reference::prompt_hash("Daily run");
    let origin = json!({"kind":"schedule","name":"daily"});
    control
        .call(
            "record_prompt",
            json!({"conversation_key":"conversation","text_hash":hash,"origin":origin}),
        )
        .unwrap();
    let list = serde_json::to_value(prompts.lock().unwrap().list()).unwrap();
    assert_eq!(list[0]["origin"], origin);
    assert_eq!(list[0]["text_hash"], hash);
    for wrong in [
        json!({"conversation_key":"conversation","text_hash":"abc","origin":origin}),
        json!({"conversation_key":"","text_hash":hash,"origin":origin}),
        json!({"conversation_key":"conversation","text_hash":hash,"origin":{"kind":"agent"}}),
    ] {
        assert!(control.call("record_prompt", wrong).is_err());
    }
    assert_eq!(prompts.lock().unwrap().list().len(), 1);
}

#[test]
fn plugin_state_methods_require_a_supervised_caller() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    for (name, arguments) in [
        ("deletions_list", json!({})),
        (
            "deletions_transition",
            json!({"id":"1-2-3","expected":"prepared","next":"ready"}),
        ),
        ("deletions_recover_prepared", json!({"id":"1-2-3"})),
    ] {
        let error = control.call(name, arguments).unwrap_err().to_string();
        assert!(error.contains("supervised"), "{name}: {error}");
    }
}

#[test]
fn history_deletion_is_for_owners_and_one_exited_conversation() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut stranger = Control::new(host);
    let empty = vendetta_agents::agents::deletion::Deletion {
        targets: Vec::new(),
        panes: Vec::new(),
        entries: Vec::new(),
        server: String::new(),
        scopes: Vec::new(),
        scoped_members: Vec::new(),
        places: Vec::new(),
    };
    for (name, arguments) in [
        ("plan_history_deletion", json!({"id":"history-1"})),
        ("delete_history", json!({"plan":empty})),
    ] {
        let error = stranger.call(name, arguments).unwrap_err().to_string();
        assert!(error.contains("owner_only"), "{name}: {error}");
    }
    let (_dir, mut control) = plugin_control(true);
    let error = control
        .call("plan_history_deletion", json!({"id":"history-1"}))
        .unwrap_err()
        .to_string();
    assert!(error.contains("call list_history first"), "{error}");
    // Nothing but one conversation: no terminals, and never none or several.
    let mut closing = empty.clone();
    closing.targets.push((
        vendetta_agents::agents::deletion::Kind::Pane,
        TerminalRef {
            server: "s".into(),
            target: "$1:@1.%1".into(),
        },
    ));
    for plan in [empty, closing] {
        let error = control
            .call("delete_history", json!({ "plan": plan }))
            .unwrap_err()
            .to_string();
        assert!(error.contains("one exited conversation"), "{error}");
    }
    assert!(
        control
            .call("delete_history", json!({"plan":{}, "id":"history-1"}))
            .is_err()
    );
}

#[test]
fn deletion_transitions_validate_before_touching_the_journal() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    for arguments in [
        json!({"id":"../x","expected":"prepared","next":"ready"}),
        json!({"id":"1-2-3","expected":"deleted","next":"ready"}),
        json!({"id":"1-2-3","expected":"prepared","next":"deleted"}),
        json!({"id":"1-2-3","expected":"prepared","next":"ready","directory":"/tmp"}),
        json!({"id":"1-2-3","expected":"unknown","next":"ready"}),
    ] {
        assert!(
            control.call("deletions_transition", arguments).is_err(),
            "transition accepted"
        );
    }
    assert!(control.call("deletions_list", json!({"x":1})).is_err());
    assert!(
        control
            .call("deletions_recover_prepared", json!({"request":{}}))
            .is_err()
    );
}

#[test]
fn final_reads_and_replacement_checks_validate_their_arguments() {
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let reference = json!({
        "provider":"fixture","session_id":"s","conversation":"c",
        "path":dir.path().join("missing.jsonl"),"record_id":"r",
        "digest":"0".repeat(64),"offset":0,"device":0,"inode":0
    });
    let error = control
        .call("read_final", json!({"reference":reference}))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Exact final transcript is unavailable"),
        "{error}"
    );
    let mut invalid = reference.clone();
    invalid["provider"] = json!("agy");
    assert_eq!(
        control
            .call("read_final", json!({"reference":invalid}))
            .unwrap_err()
            .to_string(),
        "Unsupported final provider"
    );
    assert!(control.call("read_final", json!({})).is_err());
    assert_eq!(
        control
            .call(
                "process_replaced",
                json!({"previous":"not a key","current":"not a key"})
            )
            .unwrap(),
        json!({"replaced":false})
    );
    assert!(
        control
            .call("process_replaced", json!({"previous":"only"}))
            .is_err()
    );
    // Proven gone: a process of another boot, or a sandbox's whose project
    // is no longer recorded; never a key it cannot read.
    let earlier =
        vendetta_protocol::process_key("00000000-0000-0000-0000-000000000000", "claude", 1, "1");
    assert_eq!(
        control
            .call("process_gone", json!({"process_key": earlier}))
            .unwrap(),
        json!({"gone": true, "project_removed": false})
    );
    let own = vendetta_protocol::process_key(
        vendetta_ui_common::process::boot_id(),
        "claude",
        std::process::id(),
        &vendetta_agents::agents::discovery::process_start(std::process::id()),
    );
    assert_eq!(
        control
            .call("process_gone", json!({"process_key": own}))
            .unwrap(),
        json!({"gone": false, "project_removed": false})
    );
    let sandbox = vendetta_protocol::sandbox_key("vendetta-test-removed", &earlier).unwrap();
    assert_eq!(
        control
            .call("process_gone", json!({"process_key": sandbox}))
            .unwrap(),
        json!({"gone": true, "project_removed": true})
    );
    assert_eq!(
        control
            .call("process_gone", json!({"process_key": "not a key"}))
            .unwrap(),
        json!({"gone": false, "project_removed": false})
    );
}

#[test]
fn replacement_recovery_requires_exact_live_and_exited_process_evidence() {
    let boot = vendetta_ui_common::process::boot_id();
    let pid = std::process::id();
    let start = discovery::process_start(pid);
    let current = process_key(boot, "fixture", pid, &start);
    let replaced = process_key(boot, "fixture", pid, "1");
    assert!(replaced_process_exited(&replaced, &current));
    let other_boot = "00000000-0000-0000-0000-000000000000";
    assert!(replaced_process_exited(
        &process_key(other_boot, "fixture", pid, &start),
        &current
    ));
    for invalid in [
        current.clone(),
        "vendetta:process:v1/999999:missing".into(),
        process_key("invalid-boot", "fixture", pid, "1"),
        process_key(boot, "codex", pid, "1"),
        process_key(boot, "fixture", pid, &format!("0{start}")),
        process_key(boot, "fixture", pid, &format!("+{start}")),
        serialized_key("process", &[boot, "fixture", &format!("0{pid}"), &start]),
    ] {
        assert!(!replaced_process_exited(&invalid, &current), "{invalid}");
    }
    assert!(!replaced_process_exited(
        &replaced,
        &process_key(boot, "fixture", pid, "2")
    ));
    assert!(!replaced_process_exited(
        &replaced,
        &process_key(other_boot, "fixture", pid, &start)
    ));
}

#[test]
fn a_handle_whose_process_exec_d_since_it_was_listed_is_stale() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    let pid = std::process::id();
    // As listed while a wrapper ran, before it exec'd the provider: the
    // same pid and start, another executable.
    let id = control.handle(Identity {
        boot: vendetta_ui_common::process::boot_id().to_owned(),
        server: String::new(),
        pane: String::new(),
        pane_pid: 0,
        pane_start: String::new(),
        pid,
        start: discovery::process_start(pid),
        provider: "fixture".parse().unwrap(),
        session_id: String::new(),
        executable: "/usr/bin/python3".into(),
    });
    let error = control
        .call(
            "read_agent",
            json!({"id": id, "lines": 1, "check_input": true}),
        )
        .unwrap_err();
    assert!(error.downcast_ref::<Stale>().is_some(), "{error:#}");
}

#[test]
fn agent_info_reads_an_exact_listed_conversation() {
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let id = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";
    let folder = dir.path().join("sessions/-project");
    fs::create_dir_all(&folder).unwrap();
    let transcript = folder.join(format!("2026-10-30T01-00-00-000Z_{id}.jsonl"));
    let records = [
        json!({"type":"session","version":3,"id":id,"cwd":dir.path()}),
        json!({"type":"model_change","model":"anthropic/claude-opus-5-5"}),
        json!({"type":"thinking_level_change","thinkingLevel":"high","configured":null}),
    ];
    fs::write(
        &transcript,
        records
            .iter()
            .map(|record| format!("{record}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.provider = "fixture".into();
    entry.session_id = id.into();
    entry.session_file = transcript.to_string_lossy().into_owned();
    let key = vendetta_agents::agents::lifecycle::conversation(&entry);
    control.archives.insert("history-1".into(), entry);
    let info = control
        .call("agent_info", json!({"id":"history-1"}))
        .unwrap();
    assert_eq!(info["provider"], "fixture");
    assert_eq!(info["id"], "history-1");
    assert_eq!(info["conversation_key"], key);
    assert_eq!(info["model"]["id"], "claude-opus-5-5");
    assert_eq!(info["model"]["effort"], "high");
    assert!(info["context"].is_null());
    assert_eq!(
        control.transcript_paths["history-1"],
        fs::canonicalize(&transcript).unwrap()
    );
    for arguments in [
        json!({}),
        json!({"id":"history-1","conversation_key":key}),
        json!({"id":"history-1","lines":1}),
        json!({"id":"unknown"}),
    ] {
        assert!(
            control.call("agent_info", arguments.clone()).is_err(),
            "{arguments}"
        );
    }
}

#[test]
fn agent_commands_lists_a_recorded_conversations_provider_commands() {
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.provider = "fixture".into();
    let key = vendetta_agents::agents::lifecycle::conversation(&entry);
    control.archives.insert("history-1".into(), entry);
    let listed = control
        .call("agent_commands", json!({"id":"history-1"}))
        .unwrap();
    assert_eq!(listed["provider"], "fixture");
    assert_eq!(listed["id"], "history-1");
    assert_eq!(listed["conversation_key"], key);
    assert_eq!(listed["live"], false);
    let commands = listed["commands"].as_array().unwrap();
    let compact = commands
        .iter()
        .find(|command| command["name"] == "compact")
        .unwrap();
    assert_eq!(compact["source"], "builtin");
    assert!(compact["description"].is_string());
    for arguments in [
        json!({}),
        json!({"id":"history-1","conversation_key":key}),
        json!({"id":"history-1","lines":1}),
        json!({"id":"unknown"}),
    ] {
        assert!(
            control.call("agent_commands", arguments.clone()).is_err(),
            "{arguments}"
        );
    }
}

#[test]
fn conversation_keys_name_live_agents_before_recorded_conversations() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let live = Agent {
        provider: "claude".parse().unwrap(),
        title: String::new(),
        pid: u32::MAX,
        session_id: crate::test_support::CLAUDE_ID.into(),
        state: State::Idle,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: String::new(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        turn_started_ms: None,
    };
    let mut recorded = crate::test_support::exited_entry(dir.path());
    recorded.session_file = "/saved/rollout.jsonl".into();
    let live_key = vendetta_agents::agents::names::key(&live.provider, live.pid, &live.session_id);
    let hint = |_: &Agent| Some(PathBuf::from("/live/transcript.jsonl"));
    assert_eq!(
        conversation_target(&live_key, [&live].into_iter(), hint, || {
            panic!("history is read only when no live agent matches")
        }),
        Some((
            "claude".into(),
            live.session_id.clone(),
            Some("/live/transcript.jsonl".into())
        ))
    );
    let recorded_key = vendetta_agents::agents::lifecycle::conversation(&recorded);
    assert_eq!(
        conversation_target(&recorded_key, [&live].into_iter(), hint, || vec![
            recorded.clone()
        ]),
        Some((
            "codex".into(),
            "thread-123".into(),
            Some("/saved/rollout.jsonl".into())
        ))
    );
    assert!(conversation_target("unknown", [&live].into_iter(), hint, || vec![recorded]).is_none());
}

#[test]
fn conversation_keys_follow_the_session_not_the_process_or_terminal() {
    let before = conversation_key("boot-a", "fixture", 20, "30", "thread");
    assert_eq!(
        before,
        conversation_key("boot-b", "fixture", 50, "60", "thread")
    );
    assert_ne!(
        before,
        conversation_key("boot-b", "codex", 50, "60", "thread")
    );
    assert_ne!(
        before,
        conversation_key("boot-b", "fixture", 50, "60", "other")
    );
}

#[test]
fn process_keys_distinguish_restarts_and_supply_the_missing_session_fallback() {
    let process = process_key("boot-a", "fixture", 20, "30");
    assert_eq!(process, conversation_key("boot-a", "fixture", 20, "30", ""));
    assert_ne!(process, process_key("boot-a", "fixture", 20, "31"));
    assert_ne!(process, process_key("boot-b", "fixture", 20, "30"));
    assert_ne!(
        process,
        conversation_key("boot-a", "fixture", 20, "30", "thread")
    );
}

#[test]
fn each_method_has_one_handler() {
    let mut seen = HashSet::new();
    for (name, _) in METHODS.iter().flat_map(|methods| methods.iter()) {
        assert!(seen.insert(*name), "{name} is served twice");
    }
    assert_eq!(seen.len(), 144);
}

#[test]
fn a_worker_alone_reads_its_coordinator_off_and_refuses_a_coordinators_methods() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    // Off, holding nothing; which worker runs the Master is the enrollment's,
    // which a host that joined a coordinator keeps whatever its link says.
    let status = control.call("coordinator_status", json!({})).unwrap();
    assert_eq!(
        (&status["state"], &status["leases"]),
        (&json!("off"), &json!([]))
    );
    assert!(control.call("coordinator_status", json!({"x": 1})).is_err());
    // No coordinator: no workers, and nowhere to keep an icon.
    assert_eq!(
        control.call("list_workers", json!({})).unwrap(),
        json!({"workers": []})
    );
    let error = control
        .call(
            "worker_set_icon",
            json!({"id": "00112233aabbccdd", "icon": "cloud"}),
        )
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("coordinator_unreachable:"), "{error}");
    let error = control
        .call(
            "worker_set_icon",
            json!({"id": "00112233aabbccdd", "icon": "rocket"}),
        )
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("invalid icon:"), "{error}");
    for (method, arguments) in [
        ("coordinator_invite", json!({"name": "arch"})),
        ("coordinator_remove", json!({"id": "00112233aabbccdd"})),
        ("list_releases", json!({})),
        ("rollout_start", json!({"revision": "abc"})),
        ("rollout_status", json!({})),
    ] {
        let error = control.call(method, arguments).unwrap_err().to_string();
        assert!(error.starts_with("not_coordinator:"), "{method}: {error}");
    }
}

#[test]
fn deliver_first_checks_its_bounds_and_says_when_the_agent_is_gone() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let earlier =
        vendetta_protocol::process_key("00000000-0000-0000-0000-000000000000", "claude", 1, "1");
    for wait in [0, 15_001] {
        let error = control
            .call("deliver_first", json!({"agent": earlier, "wait_ms": wait}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("wait_ms"), "{error}");
    }
    assert!(
        control
            .call(
                "deliver_first",
                json!({"agent": earlier, "wait_ms": 10, "prompt": "  "})
            )
            .is_err()
    );
    // Nothing lists it and its process is of another boot: gone, nothing sent.
    let gone = control
        .call(
            "deliver_first",
            json!({"agent": earlier, "wait_ms": 10, "prompt": "hi"}),
        )
        .unwrap();
    assert_eq!(gone["outcome"], "gone", "{gone}");
    // Its own process, not listed: still waiting once the wait ends.
    let own = vendetta_protocol::process_key(
        vendetta_ui_common::process::boot_id(),
        "claude",
        std::process::id(),
        &vendetta_agents::agents::discovery::process_start(std::process::id()),
    );
    let waiting = control
        .call("deliver_first", json!({"agent": own, "wait_ms": 10}))
        .unwrap();
    assert_eq!(waiting["outcome"], "waiting", "{waiting}");
}

#[test]
fn an_agent_whose_status_reads_unknown_is_still_known_by_its_conversation() {
    let live = json!({"agents": [{"conversation_key": "restarted", "state": "unknown"}]});
    let history = json!({"entries": [{"conversation_key": "past", "exited": true}]});
    let keys = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
    assert_eq!(
        unlisted(&keys(&["restarted", "past"]), &live, &history),
        None
    );
    assert_eq!(
        unlisted(&keys(&["restarted", "nowhere"]), &live, &history).map(String::as_str),
        Some("nowhere")
    );
    let listed = known(&keys(&["restarted"]), &live, &history);
    assert_eq!(listed[0].state, "unknown");
}
