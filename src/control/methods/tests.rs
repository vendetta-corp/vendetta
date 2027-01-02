//! Tests for control socket method helpers and agent resolution.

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
fn unmuting_clears_both_conversation_and_process_keys() {
    let live = json!([
        {"process_key": "p1", "conversation_key": "c1"},
    ]);
    let mut mutes = vendetta_agents::agents::mutes::Mutes::from(["p1".to_owned(), "c1".to_owned()]);
    let to_clear = Control::unmute_keys_for("c1", "c1", &live);
    vendetta_agents::agents::mutes::set(&mut mutes, &to_clear, false).unwrap();
    assert!(!vendetta_agents::agents::mutes::muted(&mutes, "c1", "p1"));
}

#[test]
fn mute_checks_raw_key_alignment_when_two_process_keys_share_one_conversation() {
    let mut teams = vendetta_agents::agents::teams::Teams::default();
    teams
        .assign("lead", &["c1".to_owned(), "p2".to_owned()])
        .unwrap();
    let pairs = vec![
        ("p1".to_owned(), "c1".to_owned()),
        ("p1-dup".to_owned(), "c1".to_owned()),
        ("p2".to_owned(), "c2".to_owned()),
    ];
    assert!(Control::ensure_manages_all(&teams, "lead", &pairs).is_ok());
    let outsider = vec![
        ("p1".to_owned(), "c1".to_owned()),
        ("p1-dup".to_owned(), "c1".to_owned()),
        ("p3".to_owned(), "c3".to_owned()),
    ];
    assert!(Control::ensure_manages_all(&teams, "lead", &outsider).is_err());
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
        id: 0,
        at,
        server: server.into(),
        panes: Arc::default(),
        unplaced: Arc::default(),
        processes: Arc::new(HashMap::new()),
        backgrounds: HashMap::new(),
        pid_info: Arc::new(HashMap::new()),
        generation: scan_generation(),
        launches: launch_generation(),
        names: vendetta_agents::agents::names::current(),
    })
}

/// An agent that asks as it starts is newer than the scan its call reuses.
#[test]
fn an_agent_newer_than_the_last_scan_learns_its_key() {
    let world = crate::world::World::new();
    let agent = world.spawn(&world.project("work"), "new");
    let host = vendetta_agents::terminals::terminal::open(Some(world.socket.clone())).unwrap();
    let shared = SharedScan::default();
    shared.offer(&scan_at(std::time::Instant::now(), "before the agent"));
    let mut control = Control::new(host)
        .owner(Owner::Always)
        .peer(agent.pid)
        .sharing_scans(shared);
    let told = crate::control::server::agent_key(&mut control, json!({})).unwrap();
    assert_eq!(told["conversation_key"], json!(agent.key()));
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
    // So does a name, which a scan titles agents with, before the watcher sees it.
    let shared = fresh.shared.clone().unwrap();
    shared.offer(&scan_at(std::time::Instant::now(), "unnamed"));
    assert_eq!(fresh.recent_scan(recent_read()).unwrap().server, "unnamed");
    vendetta_agents::agents::names::set("vendetta:conversation:v1/5:codex/1:x", "Renamed").unwrap();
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
        let before = vendetta_protocol_rt::process::opens();
        control
            .read(|control| control.call("list_agents", json!({})))
            .unwrap();
        vendetta_protocol_rt::process::opens() - before
    };
    let first = read(&mut watcher);
    // A status record changed since the watcher's scan.
    invalidate_scans();
    let again = read(&mut app);
    let reused = read(&mut relayed);
    // What a read of an agent's progress, todos, or question added when it
    // found no current scan: the whole process table, for its pane's ancestry.
    let before = vendetta_protocol_rt::process::opens();
    discovery::processes();
    let ancestry = vendetta_protocol_rt::process::opens() - before;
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

#[test]
fn concurrent_readers_trigger_one_snapshot() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let shared = SharedScan::default();
    let readers = 8;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(readers));
    let handles: Vec<_> = (0..readers)
        .map(|_| {
            let path = dir.path().join("no-tmux");
            let shared = shared.clone();
            let barrier = barrier.clone();
            vendetta_instance::spawn(move || {
                let host = vendetta_agents::terminals::terminal::open(Some(path)).unwrap();
                let mut control = Control::new(host).sharing_scans(shared);
                barrier.wait();
                let before = vendetta_protocol_rt::process::opens();
                control
                    .read(|control| control.call("list_agents", json!({})))
                    .unwrap();
                vendetta_protocol_rt::process::opens() - before
            })
        })
        .collect();
    let opens: Vec<u64> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    let scanned = opens.iter().filter(|&&count| count > 0).count();
    assert_eq!(
        scanned, 1,
        "expected 1 concurrent reader to scan /proc, got {scanned}: {opens:?}"
    );
}

#[test]
fn snapshot_rescans_on_server_change_keeping_single_flight() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join("no-tmux");
    let shared = SharedScan::default();
    shared.offer(&scan_at(std::time::Instant::now(), "other-server"));

    let host = vendetta_agents::terminals::terminal::open(Some(path.clone())).unwrap();
    let expected_server = host.server_key().unwrap();
    assert_ne!(expected_server, "other-server");

    let readers = 8;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(readers));
    let handles: Vec<_> = (0..readers)
        .map(|_| {
            let path = path.clone();
            let shared = shared.clone();
            let barrier = barrier.clone();
            vendetta_instance::spawn(move || {
                let host = vendetta_agents::terminals::terminal::open(Some(path)).unwrap();
                let mut control = Control::new(host).sharing_scans(shared);
                barrier.wait();
                let before = vendetta_protocol_rt::process::opens();
                let (server, _) = control.read(|control| control.snapshot()).unwrap();
                (server, vendetta_protocol_rt::process::opens() - before)
            })
        })
        .collect();
    let results: Vec<(String, u64)> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    for (server, _) in &results {
        assert_eq!(server, &expected_server);
    }
    let scanned = results.iter().filter(|(_, count)| *count > 0).count();
    assert_eq!(
        scanned, 1,
        "expected 1 concurrent reader to rescan /proc after server change, got {scanned}: {results:?}"
    );
}

fn plugin_control(supervised: bool) -> (tempfile::TempDir, Control) {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    (dir, Control::new(host).supervised(move || supervised))
}

/// What changes the library is the owner's decision, skips included: a supervised
/// plugin is refused, and one relaying the owner's decision from the app gets past
/// the check (to the library, absent here).
#[test]
fn a_library_change_is_the_owners_decision() {
    vendetta_layers_testing::serve();
    // Each call, and what it reaches past the owner's check: the library, which
    // no plugin runs here.
    let library = "The library plugin is not running";
    let calls = [
        ("skill_install", json!({"source": "/x"}), library),
        ("skill_update", json!({"name": "x", "commit": "0"}), library),
        ("skill_remove", json!({"name": "x"}), library),
        (
            "mcp_add",
            json!({"name": "x", "url": "https://x.example/mcp"}),
            library,
        ),
        ("mcp_remove", json!({"name": "x"}), library),
        (
            "mcp_login_begin",
            json!({"name": "x", "redirect": "http://127.0.0.1:1/"}),
            library,
        ),
        (
            "mcp_login_finish",
            json!({"session": "s", "code": "c", "state": "t"}),
            library,
        ),
        ("skip_set", json!({"add": ["mcp:x"]}), library),
    ];
    let (_dir, mut plugin) = plugin_control(true);
    let (_dir, control) = plugin_control(true);
    let mut relay = control.relays_owner(|| true);
    for (method, params, past) in &calls {
        let refused = plugin.call(method, params.clone()).unwrap_err().to_string();
        assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
        let relayed = format!("{:#}", relay.call(method, params.clone()).unwrap_err());
        assert!(relayed.starts_with(past), "{method}: {relayed}");
    }
}

/// The methods whose own handler asks for the owner, as [`reach::OF_THE_OWNER`]'s are asked for
/// before they are routed: a plugin that does not speak for them is refused.
const ASK_THEMSELVES: &str = "
    chat_log chat_log_changes chat_log_chats chat_log_file chat_log_page chat_log_row
    group_add group_add_person group_ask_again group_attach group_cancel_ask group_create group_delete group_interrupt
    group_list group_mute group_remove group_rename group_send
    mcp_add mcp_login_begin mcp_login_finish mcp_remove owner_agents_confirm skill_install
    skill_remove skill_update skip_set workflow_install workflow_remove workflow_set
    workflow_update";

/// The owner's at their terminal alone: no plugin's, whatever it relays.
const AT_THE_TERMINAL: &str = "mcp_import skill_import tools_harness_import";

/// What a supervised plugin may call though it does not speak for the owner, as far as each
/// method's own rules (its role, whose agent it is, secrets' policy) let it.
const ANY_PLUGIN: &str = "
    acknowledge_members actions activity add_person_note agent_commands agent_in_window
    agent_info agent_instructions agent_key agent_known agent_location agent_note
    agent_notes agent_order agent_place agent_plan alert alerts annotate_agents
    answer_agent_question app_address assign_agents auto_delete_plan bind_session_profile
    caller_identity cancel_alert cancel_prompt canvas_color chat_people chat_stands chat_takes
    check_links
    check_project_file chooser_focus_master chooser_shown claude_login claude_push
    claude_sync close_agent close_idle_agent command_feed_take command_mode config_reload
    confirm_master_start conversation_unsaved coordinator_status
    create_agent create_schedule credential_list delete_bound_chats delete_schedule
    deletions_list deletions_recover_prepared deletions_transition deliver_first
    deliver_notifications dictation_state disable_schedule edit_prompt enable_schedule
    expose_public expose_report expose_sync expose_targets fleet_resources focus_agent
    focus_sandbox_agent focus_window git_login git_report git_targets
    group_file group_kept group_leave group_member group_person group_read group_stop group_turn harness_call
    harness_limits harness_logo harnesses hear_prompt hello hold_alerts host_calls host_list host_options host_reply
    host_take idle_agent_status interrupt_agent jobs kill_agent launch_options lease_fence
    leave_share list_agents list_history list_order list_projects list_releases
    list_sandboxes list_schedules list_tmux_sessions list_workers live live_end live_set
    master_feed master_location mcp_list mute_agents notification_delivered notifications
    notify_reply open_project overview owner_agents page_state people people_overview
    people_remove_plan person_group_file person_group_leave person_group_read person_group_send
    person_group_stop person_groups person_notes picture_read picture_report picture_targets pictures pins
    plan_history_deletion plan_selection plugin_call plugin_install_confirm
    plugin_install_retry plugin_installs plugin_offers plugin_prompt plugin_runs plugin_secret_read
    plugin_secret_references plugin_secret_save plugin_secret_update prepare_agent_messages
    preview_schedule previous_agent process_gone process_replaced project_colors
    project_files prompts provider_inherits provider_targets proxy_report proxy_sync
    proxy_target proxy_targets public_address queue_prompt quiet_schedule raise_event read_agent
    read_agent_approval read_agent_dialog read_agent_file read_agent_file_image
    read_agent_history read_agent_live read_agent_messages read_agent_page read_agent_progress
    read_agent_jobs read_agent_question read_agent_todos read_agent_tool read_final read_page record_prompt
    release_agents remote_service_call rename_agent report_dictation report_health
    report_shown resources_snapshot restart_agent resume_agent rollout_status run_schedule
    sandbox_fetch sandbox_project_create sandbox_project_finish sandbox_project_remove_plan
    sandbox_projects sandbox_runtimes sandbox_start sandbox_stats sandbox_stop
    sandbox_update sandboxes_update_all save_page_state schedule_history schedule_remove
    schedule_snapshot schedule_sync schedule_upsert scheduler_status screen
    secret_approvals_confirmed secret_ask
    secret_audit secret_caller secret_config secret_confirm secret_confirmed secret_decide
    secret_fill secret_grants secret_policy secret_policy_confirm secret_policy_set
    secret_request secret_requests secret_reveal secret_revoke secret_run secret_save
    secret_save_check secret_search secret_status send_image send_message service_call
    service_reply service_take services set_actions set_agent_choice set_agent_order
    set_agent_plan set_command_mode set_declared set_harness set_managers set_pin
    set_providers set_services set_team_choice set_team_updates share_items_report shares
    sharing_sources skill_list skill_review stage_agent_file start_master start_scheduler
    stop_scheduler subscribe tailnet take_waiting team team_update teams test_notification tools_caller
    tools_report tools_status tools_targets transcript_part trigger_schedule ui_call
    ui_contributions ui_page ui_page_keys ui_remove_page ui_reply ui_set_contributions
    ui_set_page ui_take update_schedule wait_for_agent waiting_deletions window_viewports worker_memory
    worker_status workflow_effective workflow_review workflows";

/// Every method of the socket is on one list of who may call it, and the lists hold.
#[test]
fn a_plugin_that_does_not_speak_for_the_owner_is_refused_what_is_the_owners() {
    use vendetta_protocol::reach::OF_THE_OWNER;
    vendetta_layers_testing::serve();
    let words = |list: &'static str| list.split_whitespace();
    let mut listed = std::collections::BTreeSet::new();
    let lists = [ASK_THEMSELVES, AT_THE_TERMINAL, ANY_PLUGIN];
    for method in (OF_THE_OWNER.iter().copied()).chain(lists.into_iter().flat_map(words)) {
        assert!(listed.insert(method), "{method} is on two lists");
    }
    let methods: std::collections::BTreeSet<_> =
        vendetta_protocol::schema::methods().into_iter().collect();
    let missing: Vec<_> = methods.difference(&listed).collect();
    assert!(
        missing.is_empty(),
        "say who may call these: the owner's go in reach::OF_THE_OWNER: {missing:?}"
    );
    let stale: Vec<_> = listed.difference(&methods).collect();
    assert!(stale.is_empty(), "no method of the socket: {stale:?}");

    let (_dir, mut plugin) = plugin_control(true);
    let (_dir, control) = plugin_control(true);
    let mut app = control.relays_owner(|| true);
    let (_dir, control) = plugin_control(false);
    let mut owner = control.owner(vendetta_agents::agents::owner::Owner::Always);
    let owners = OF_THE_OWNER.iter().copied().chain(words(ASK_THEMSELVES));
    for method in owners.chain(words(AT_THE_TERMINAL)) {
        // No method takes a text for its arguments: whoever may call it is told so, and nothing
        // is done. Another worker's is refused here too, before it goes there.
        let elsewhere =
            json!({"at": "elsewhere", "agent": "worker:w:claude:x", "id": "worker:w:x"});
        for arguments in [json!("none"), elsewhere] {
            let refused = plugin.call(method, arguments).unwrap_err().to_string();
            assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
        }
        let may = |control: &mut Control| {
            let error = format!("{:#}", control.call(method, json!("none")).unwrap_err());
            !error.starts_with("owner_only:")
        };
        assert!(may(&mut owner), "{method} by the owner");
        let terminal = words(AT_THE_TERMINAL).any(|alone| alone == method);
        assert_eq!(may(&mut app), !terminal, "{method} by the app");
    }
}

/// A permission dialog, a plan among them, is the owner's to answer: no agent's
/// (a manager is one), no schedule's, and no ask of theirs puts it on a card.
#[test]
fn nobody_but_the_owner_answers_an_approval() {
    use vendetta_agents::agents::owner::{Gate, Owner};
    vendetta_layers_testing::serve();
    let approve = json!({"id": "none", "approval_id": "a".repeat(32), "allow": true});
    let reject =
        json!({"id": "none", "approval_id": "a".repeat(32), "allow": false, "words": "No"});
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let control = || plugin_control(false).1;
    let gate = |gate: Gate| control().peer(pid).owner(Owner::Gate(gate.into()));
    let mut manager = gate(Gate::new(pid));
    manager.speak_for(Some(vendetta_agents::agents::prompts::Origin::of(
        vendetta_agents::agents::prompts::OriginKind::Agent,
        Some("Lead".into()),
    )));
    for (who, mut caller) in [
        ("an agent", control().peer(pid)),
        ("a process of an agent's", gate(Gate::new(pid))),
        ("a manager", manager),
        ("a schedule's turn", control()),
    ] {
        for answer in [&approve, &reject] {
            let refused = caller.call("answer_agent_approval", answer.clone());
            let refused = refused.unwrap_err().to_string();
            assert!(refused.starts_with("owner_only:"), "{who}: {refused}");
        }
        // Nor does one of them end a turn that waits on an approval.
        let over = json!({"id": "none", "approval": true});
        let refused = caller.call("interrupt_agent", over).unwrap_err();
        assert!(
            refused.to_string().starts_with("owner_only:"),
            "{who}: {refused}"
        );
        let plain = caller.call("interrupt_agent", json!({"id": "none"}));
        assert_eq!(plain.unwrap()["rejected"], true, "{who}");
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(crate::control::delegated::never_asked(
        "answer_agent_approval"
    ));
    // The owner gets past the check; words go only with a plan's rejection.
    let mut owner = control().owner(Owner::Always);
    let gone = owner.call("answer_agent_approval", reject).unwrap();
    assert_eq!(gone["rejected"], true, "{gone}");
    let over = owner.call("interrupt_agent", json!({"id": "none", "approval": true}));
    assert_eq!(over.unwrap()["rejected"], true);
    let mut both = approve;
    both["words"] = json!("Yes, but");
    assert!(owner.call("answer_agent_approval", both).is_err());
}

/// A harness whose plugin is not installed waits for an install, not a declaration.
#[test]
fn an_undeclared_harness_is_one_whose_plugin_is_installed() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        "[harnesses.codex]\ncommand = ['/bin/sh']\n[harnesses.agy]\ncommand = ['/bin/sh']\n\
         [harnesses.omp]\ncommand = ['/no/omp']\n[plugins.harness-agy]\ncommand = ['stand-in']\n",
    )
    .unwrap();
    vendetta_base::config::set_running(Some(path));
    let config = vendetta_base::config::load_current().unwrap();
    vendetta_agents::agents::harnesses::configure(&config.harnesses);
    let (_dir, mut control) = plugin_control(true);
    let listed = control.call("harnesses", json!({})).unwrap();
    // Codex's binary is not beside this test's; agy's table names its own.
    assert_eq!(listed["undeclared"], json!(["agy"]), "{listed}");
    let unfound = listed["unfound"].as_array().unwrap();
    assert!(
        unfound.contains(&json!({"id": "omp", "program": "/no/omp"})),
        "{listed}"
    );
}

/// What the harnesses hold, and taking it into the library, are the owner's
/// at their terminal alone: no supervised plugin, one that relays the owner's
/// decisions neither, lists or removes, and the owner gets past the check.
#[test]
fn a_harness_import_is_the_owners_at_their_terminal_alone() {
    vendetta_layers_testing::serve();
    let calls = [
        (
            "tools_harness_import",
            json!({"op": "remove", "harness": "claude", "skills": ["x"]}),
        ),
        ("tools_harness_import", json!({"op": "list"})),
        ("skill_import", json!({"skills": ["x"]})),
        ("mcp_import", json!({"names": ["x"]})),
    ];
    let (_dir, control) = plugin_control(true);
    let mut relay = control.relays_owner(|| true);
    let (_dir, mut plugin) = plugin_control(true);
    for (method, params) in &calls {
        for caller in [&mut plugin, &mut relay] {
            let refused = caller.call(method, params.clone()).unwrap_err().to_string();
            assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
        }
    }
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut owner = Control::new(host).owner(vendetta_agents::agents::owner::Owner::Always);
    let listed = owner
        .call("tools_harness_import", json!({"op": "list"}))
        .unwrap();
    // Every running harness answers for itself: one that registers nothing says so.
    for (harness, answer) in listed["results"].as_object().unwrap() {
        let error = answer["error"].as_str().unwrap_or_default();
        assert!(error.contains("unsupported"), "{harness}: {answer}");
    }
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
    assert_eq!(
        control.origin_for_sandbox(None).unwrap()["kind"],
        "unconfirmed"
    );
    let mut owner = control
        .peer(std::process::id())
        .owner(vendetta_agents::agents::owner::Owner::Always);
    assert_eq!(owner.origin_for_sandbox(None).unwrap()["kind"], "owner");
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
    let owner = |host| {
        Control::new(host)
            .peer(std::process::id())
            .owner(vendetta_agents::agents::owner::Owner::Always)
    };
    let mut control = owner(host).coordinator_link(true).linked_owner(true);
    for claim in ["owner", "worker", "unconfirmed"].map(|kind| json!({"kind": kind})) {
        assert_eq!(
            control.origin_for_sandbox(Some(claim.clone())).unwrap(),
            claim
        );
    }
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut control = owner(host).sandbox_link(true);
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
        OriginKind::Unconfirmed,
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
    let (_dir, control) = plugin_control(true);
    let mut control = control.relays_owner(|| true);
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

/// An agent missing from its list would pass for an ended one.
#[test]
fn a_worker_that_does_not_know_all_its_agents_decides_no_deletion() {
    vendetta_layers_testing::serve();
    let (_dir, control) = plugin_control(true);
    let mut control = control.relays_owner(|| true);
    let agent = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let plan = json!({"targets": [], "panes": [], "entries": [], "server": ""});
    let asks = [
        ("delete_agent", json!({"agent": agent})),
        ("delete_agent", json!({"agent": agent, "exited": true})),
        ("delete_selection", json!({"plan": plan})),
        ("auto_delete_plan", json!({})),
    ];
    crate::control::server::begin_listing();
    for (name, arguments) in &asks {
        let error = control.call(name, arguments.clone()).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.starts_with("worker_starting: "), "{name}: {error}");
    }
    assert!(control.auto_delete_view().is_err());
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
#[ignore = "a child that lives until its stdin closes"]
fn waits_for_stdin() {
    let _ = std::io::stdin().read_line(&mut String::new());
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
    // Never saved: no file named for it where the harness, or the live process
    // that left it, keeps sessions.
    let own = vendetta_protocol_rt::dirs::of_test_process("home").join(".fixture/sessions");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(dir.path().join("agent/sessions")).unwrap();
    let mut agent = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "control::methods::tests::waits_for_stdin",
            "--ignored",
        ])
        .env("FIXTURE_AGENT_DIR", dir.path().join("agent"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = agent.id();
    // Just after spawn returns, its environment can still read as empty.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while vendetta_protocol_rt::process::environment(pid).is_none_or(|read| read.is_empty()) {
        assert!(std::time::Instant::now() < deadline, "the child never ran");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let strict = vendetta_layers_testing::STRICT;
    let id = "0f6c2a9e-5b1d-4c7e-9a43-2d8e6b1f7c05";
    let conversation = vendetta_protocol::conversation_key("", strict, 0, "", id);
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let boot = vendetta_ui_common::process::boot_id();
    let running = vendetta_protocol::process_key(boot, strict, pid, &start);
    let replaced = vendetta_protocol::process_key(boot, strict, pid, "1");
    for (key, process, unsaved) in [
        (conversation.as_str(), running.as_str(), true),
        (conversation.as_str(), replaced.as_str(), false),
        (conversation.as_str(), "not a key", false),
        ("not a key", running.as_str(), false),
    ] {
        let arguments = json!({"conversation_key": key, "process_key": process});
        assert_eq!(
            control.call("conversation_unsaved", arguments).unwrap(),
            json!({"unsaved": unsaved}),
            "{key} {process}"
        );
    }
    drop(agent.stdin.take());
    let _ = agent.wait();
    assert!(
        control
            .call(
                "conversation_unsaved",
                json!({"conversation_key": conversation})
            )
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

/// A held handle names its conversation only while a scan still shows it
/// whole: after /clear or /resume the same process runs another session,
/// and the earlier conversation has no live agent.
#[test]
fn a_held_handle_names_a_live_conversation_only_while_a_scan_shows_it() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    let pid = std::process::id();
    let agent = |session: &str| Agent {
        provider: "fixture".parse().unwrap(),
        title: String::new(),
        pid,
        session_id: session.into(),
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
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    };
    let pane = |session: &str| Pane {
        pid,
        agents: vec![agent(session)],
        ..crate::test_support::master_pane()
    };
    let key = |identity: &Identity| {
        conversation_key(
            &identity.boot,
            identity.provider.as_str(),
            identity.pid,
            &identity.start,
            &identity.session_id,
        )
    };
    let shown = |control: &mut Control, session: &str| {
        let mut scan = scan_at(std::time::Instant::now(), "own");
        Arc::get_mut(&mut scan).unwrap().panes = Arc::new(vec![pane(session)]);
        control.recent = Some(scan);
    };
    let before = pane("before");
    let identity = Control::identity(Some(&before), &before.agents[0]);
    let id = control.handle(identity.clone());
    shown(&mut control, "before");
    assert_eq!(
        control.live_agent(&key(&identity)).unwrap(),
        Some((id, pid))
    );
    // /clear: the same process, its pane, and its executable, another session.
    shown(&mut control, "after");
    assert_eq!(control.live_agent(&key(&identity)).unwrap(), None);
    let after = pane("after");
    let now = Control::identity(Some(&after), &after.agents[0]);
    let found = control.live_agent(&key(&now)).unwrap().unwrap();
    assert!(
        control.agents[&found.0] == now,
        "the fresh handle is the new session's"
    );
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
    control.archives.insert("history-1".into(), Arc::new(entry));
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

/// As the chats read one: by its history entry, page before page, each up to the oldest message of
/// the last, to the first message, before which there is none.
#[test]
fn a_history_entry_is_read_page_by_page_to_its_first_message() {
    const MESSAGES: i64 = 150;
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let id = "01a10c46-bcad-7172-95c1-f8d8e2f28d71";
    let folder = dir.path().join("sessions/-project");
    fs::create_dir_all(&folder).unwrap();
    let transcript = folder.join(format!("2026-10-30T01-00-00-000Z_{id}.jsonl"));
    let mut records = vec![json!({"type":"session","version":3,"id":id,"cwd":dir.path()})];
    let start = chrono::DateTime::parse_from_rfc3339("2026-10-30T01:00:00Z").unwrap();
    for at in 0..MESSAGES {
        let role = ["user", "assistant"][(at % 2) as usize];
        records.push(json!({"type":"message","id":at.to_string(),
            "timestamp":(start + chrono::Duration::seconds(at)).to_rfc3339(),
            "message":{"role":role,"stopReason":"stop",
                "content":[{"type":"text","text":format!("Note {at}")}]}}));
    }
    let lines = records.iter().map(|record| format!("{record}\n"));
    fs::write(&transcript, lines.collect::<String>()).unwrap();
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.provider = "fixture".into();
    entry.session_id = id.into();
    entry.session_file = transcript.to_string_lossy().into_owned();
    // Of an agent that runs now, as of one that exited.
    let mut running = entry.clone();
    running.boot = vendetta_ui_common::process::boot_id().into();
    running.process_start = vendetta_agents::agents::discovery::process_start(std::process::id());
    control.archives.insert("exited".into(), Arc::new(entry));
    control.archives.insert("running".into(), Arc::new(running));
    for id in ["exited", "running"] {
        let mut page = |before: Option<i64>| -> Vec<(i64, String)> {
            let mut arguments = json!({"id":id,"responses":true,"reasoning":true});
            if let Some(before) = before {
                arguments["before_ms"] = json!(before);
            }
            let read = control.call("read_agent_history", arguments).unwrap();
            let messages = read["messages"].as_array().unwrap().iter();
            messages
                .map(|message| {
                    let text = message["text"].as_str().unwrap().to_owned();
                    (message["ts_ms"].as_i64().unwrap(), text)
                })
                .collect()
        };
        let mut all = page(None);
        assert_eq!(all.len(), 60, "{id}: a page");
        loop {
            let mut earlier = page(Some(all[0].0));
            let whole = earlier.len() < 60;
            assert_eq!(earlier.pop().as_ref(), Some(&all[0]), "{id}");
            all.splice(0..0, earlier);
            if whole {
                break;
            }
        }
        let texts: Vec<&str> = all.iter().map(|(_, text)| text.as_str()).collect();
        let said: Vec<String> = (0..MESSAGES).map(|at| format!("Note {at}")).collect();
        assert_eq!(texts, said, "{id}");
        assert!(page(Some(all[0].0 - 1)).is_empty(), "{id}: none before");
    }
}

#[test]
fn an_exited_agents_process_start_is_known_within_its_boot() {
    let (dir, mut control) = plugin_control(false);
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.boot = vendetta_ui_common::process::boot_id().into();
    entry.process_start = vendetta_agents::agents::discovery::process_start(std::process::id());
    let start = vendetta_protocol_rt::process::started_ms(&entry.process_start);
    assert!(start.is_some());
    let mut earlier = entry.clone();
    earlier.boot = "earlier".into();
    control.archives.insert("now".into(), Arc::new(entry));
    control.archives.insert("earlier".into(), Arc::new(earlier));
    assert_eq!(control.process_started_ms("now"), start);
    assert_eq!(control.process_started_ms("earlier"), None);
    assert_eq!(control.process_started_ms("unknown"), None);
}

#[test]
fn an_exited_agents_relative_images_are_read_in_its_folder() {
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let id = "01a10c46-bcad-7172-95c1-f8d8e2f28d70";
    let folder = dir.path().join("sessions/-project");
    fs::create_dir_all(&folder).unwrap();
    let transcript = folder.join(format!("2026-10-30T01-00-00-000Z_{id}.jsonl"));
    let header = json!({"type":"session","version":3,"id":id,"cwd":dir.path()});
    fs::write(&transcript, format!("{header}\n")).unwrap();
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.provider = "fixture".into();
    entry.session_id = id.into();
    entry.session_file = transcript.to_string_lossy().into_owned();
    entry.cwd = dir.path().to_string_lossy().into_owned();
    vendetta_agents::agents::history::save_before_idle_stop(&entry).unwrap();
    control.archives.insert("history-1".into(), Arc::new(entry));
    let start = control
        .call("read_agent_messages", json!({"id":"history-1"}))
        .unwrap();
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    fs::write(dir.path().join("chart.png"), png).unwrap();
    let reply = json!({"type":"message","id":"m","timestamp":"2026-10-30T01:00:00Z","message":{
        "role":"assistant","stopReason":"stop",
        "content":[{"type":"text","text":"![chart](chart.png)"}]}});
    fs::write(&transcript, format!("{header}\n{reply}\n")).unwrap();
    let read = control
        .call(
            "read_agent_messages",
            json!({"id":"history-1","cursor":start["cursor"],"load_images":true}),
        )
        .unwrap();
    let message = &read["messages"][0];
    assert!(message["images_error"].is_null(), "{read}");
    assert_eq!(message["images"][0]["mime_type"], "image/png", "{read}");
}

#[test]
fn agent_commands_lists_a_recorded_conversations_provider_commands() {
    vendetta_layers_testing::serve();
    let (dir, mut control) = plugin_control(false);
    let mut entry = crate::test_support::exited_entry(dir.path());
    entry.provider = "fixture".into();
    let key = vendetta_agents::agents::lifecycle::conversation(&entry);
    control.archives.insert("history-1".into(), Arc::new(entry));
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
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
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
}

#[test]
fn a_worker_alone_reads_its_coordinator_off_and_refuses_a_coordinators_methods() {
    vendetta_layers_testing::serve();
    let (_dir, control) = plugin_control(true);
    let mut control = control.relays_owner(|| true);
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
        ("coordinator_library", json!({"id": "00112233aabbccdd"})),
        ("list_releases", json!({})),
        ("rollout_start", json!({"revision": "abc"})),
        ("rollout_status", json!({})),
    ] {
        let error = control.call(method, arguments).unwrap_err().to_string();
        assert!(error.starts_with("not_coordinator:"), "{method}: {error}");
    }
}

#[test]
fn where_plugins_run_is_the_owners_and_supervised_plugins_to_read() {
    vendetta_layers_testing::serve();
    let (_dir, mut plugin) = plugin_control(true);
    assert_eq!(
        plugin.call("plugin_runs", json!({})).unwrap(),
        json!({"away": false, "jobs": []})
    );
    let (_dir, mut other) = plugin_control(false);
    let error = other
        .call("plugin_runs", json!({}))
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("owner_only:"), "{error}");
}

#[test]
fn fleet_installs_are_the_owners_at_their_terminal_and_need_a_coordinator() {
    vendetta_layers_testing::serve();
    let calls = [
        ("plugin_installs", json!({})),
        ("plugin_install_confirm", json!({"id": 3})),
        ("plugin_install_retry", json!({"id": 3})),
    ];
    // A supervised plugin, which `require_owner` lets through, confirms nothing.
    let (_dir, mut plugin) = plugin_control(true);
    for (method, arguments) in &calls {
        let error = plugin
            .call(method, arguments.clone())
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("owner_only:"), "{method}: {error}");
    }
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut owner = Control::new(host).owner(vendetta_agents::agents::owner::Owner::Always);
    for (method, arguments) in &calls {
        let error = owner
            .call(method, arguments.clone())
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("coordinator_unreachable:"),
            "{method}: {error}"
        );
    }
    let error = owner
        .call("plugin_install_confirm", json!({"id": 3, "x": 1}))
        .unwrap_err()
        .to_string();
    assert!(error.contains("unknown field"), "{error}");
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
fn a_first_message_goes_to_the_launched_agent_of_a_pane_with_several() {
    let key = vendetta_protocol::process_key("boot", "claude", 2, "1");
    let agent = |provider: &str, process: &str| {
        json!({"provider": provider, "process_key": process,
            "conversation_key": "", "server_key": "s", "pane": "%1"})
    };
    let found = |agents: &[Value]| {
        super::handoff::launched(agents, &[&key], Some(("s", "%1")))
            .map(|agent| agent["process_key"].clone())
    };
    let (omp, other) = (agent("omp", "omp"), agent("claude", "other"));
    // By its key, wherever it is listed among the pane's agents.
    let own = agent("claude", &key);
    assert_eq!(found(&[omp.clone(), other.clone(), own]), Some(json!(key)));
    // Listed as another process: the only agent of its harness there.
    assert_eq!(found(&[omp.clone(), other.clone()]), Some(json!("other")));
    // Never another harness's, nor a guess between two.
    assert_eq!(found(std::slice::from_ref(&omp)), None);
    assert_eq!(found(&[other.clone(), agent("claude", "third")]), None);
}

#[test]
fn an_agent_whose_status_reads_unknown_is_still_known_by_its_conversation() {
    let live = json!({"agents": [{"conversation_key": "restarted", "state": "unknown"}]});
    let history = json!({"entries": [{"conversation_key": "past", "exited": true}]});
    let keys = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
    let both = keys(&["restarted", "past"]);
    assert_eq!(conversations(&both, &live, &history).unwrap(), both);
    let unknown = conversations(&keys(&["restarted", "nowhere"]), &live, &history).unwrap_err();
    assert_eq!(unknown.to_string(), "Unknown agent conversation nowhere");
    let listed = known(&keys(&["restarted"]), &live, &history);
    assert_eq!(listed[0].state, "unknown");
}

#[test]
fn a_reorder_keeps_saved_keys_no_listing_names() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    // An unreachable worker's agent and a chat past the history window are
    // in no listing now; reordering others keeps their places.
    vendetta_agents::agents::order::update(|order| {
        *order = vec!["far-worker-agent".to_owned(), "old-chat".to_owned()];
        Ok(())
    })
    .unwrap();
    let reply = control
        .call("set_agent_order", json!({"agents": ["new-b", "new-a"]}))
        .unwrap();
    assert_eq!(
        reply["order"],
        json!(["far-worker-agent", "old-chat", "new-b", "new-a"])
    );
}

#[test]
fn pins_are_the_owners_and_refuse_an_unknown_agent() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let pinned = control
        .call("set_pin", json!({"project": "web", "pinned": true}))
        .unwrap();
    assert_eq!(pinned, json!({"agents": [], "projects": ["web"]}));
    let pinned = control
        .call(
            "set_pin",
            json!({"project": "ios", "pinned": true, "before": "web"}),
        )
        .unwrap();
    assert_eq!(pinned["projects"], json!(["ios", "web"]));
    // No live agent or recorded conversation has it: refused, nothing changes.
    let refused = control
        .call("set_pin", json!({"agent": "nowhere", "pinned": true}))
        .unwrap_err();
    assert!(refused.to_string().contains("Unknown agent"), "{refused}");
    // Unpinning an unknown one changes nothing; a pinned one unpins.
    vendetta_agents::agents::pins::update(|pins| pins.agent("gone-chat", true)).unwrap();
    let same = control
        .call("set_pin", json!({"agent": "nowhere", "pinned": false}))
        .unwrap();
    assert_eq!(same["agents"], json!(["gone-chat"]));
    let unpinned = control
        .call("set_pin", json!({"agent": "gone-chat", "pinned": false}))
        .unwrap();
    assert_eq!(unpinned["agents"], json!([]));
    for both in [
        json!({"pinned": true}),
        json!({"agent": "a", "project": "web", "pinned": true}),
        json!({"project": "", "pinned": true}),
    ] {
        assert!(control.call("set_pin", both.clone()).is_err(), "{both}");
    }
    assert_eq!(
        control.call("pins", json!({})).unwrap(),
        json!({"agents": [], "projects": ["ios", "web"]})
    );
    // A caller that is not the owner, as an agent is not, is refused.
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut stranger = Control::new(host)
        .peer(std::process::id())
        .supervised(|| false);
    let refused = stranger
        .call("set_pin", json!({"project": "kit", "pinned": true}))
        .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused}");
    assert_eq!(
        vendetta_agents::agents::pins::current().projects,
        ["ios", "web"]
    );
}

#[test]
fn manager_updates_are_the_owners_global_or_per_manager_and_refuse_a_non_manager() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    vendetta_agents::agents::teams::update(|teams| teams.assign("mgr", &["member".to_owned()]))
        .unwrap();
    let view = control.call("teams", json!({})).unwrap();
    assert_eq!(view["team_updates"], json!(false), "{view}");
    assert_eq!(view["teams"][0]["team_updates"], json!(false), "{view}");
    let set = control
        .call("set_team_updates", json!({"agent": "mgr", "on": true}))
        .unwrap();
    assert_eq!(set, json!({"agent": "mgr", "on": true}));
    let view = control.call("teams", json!({})).unwrap();
    assert_eq!(view["team_updates"], json!(false), "{view}");
    assert_eq!(view["teams"][0]["team_updates"], json!(true), "{view}");
    // The global value leaves the override as it is.
    let set = control
        .call("set_team_updates", json!({"on": true}))
        .unwrap();
    assert_eq!(set, json!({"on": true}));
    assert_eq!(
        vendetta_agents::agents::teams::current().managers["mgr"].team_updates,
        Some(true)
    );
    let set = control
        .call("set_team_updates", json!({"agent": "mgr", "on": false}))
        .unwrap();
    assert_eq!(set, json!({"agent": "mgr", "on": false}));
    for refused in [
        json!({"agent": "member", "on": true}),
        json!({"agent": "nowhere", "on": true}),
    ] {
        assert!(
            control.call("set_team_updates", refused.clone()).is_err(),
            "{refused}"
        );
    }
    // A caller that is not the owner, as an agent is not, is refused.
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut stranger = Control::new(host)
        .peer(std::process::id())
        .supervised(|| false);
    let refused = stranger
        .call("set_team_updates", json!({"on": false}))
        .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused}");
    assert!(vendetta_agents::agents::teams::current().team_updates);
}

#[test]
fn a_quiet_schedules_turn_is_marked_and_unmarked_by_the_owner_and_no_agent() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let now = chrono::Utc::now().timestamp_millis();
    let set = control
        .call(
            "quiet_schedule",
            json!({"agent": "sched-conv", "schedule": "nightly", "on": true}),
        )
        .unwrap();
    assert_eq!(set, json!({"agent": "sched-conv", "on": true}));
    assert!(vendetta_agents::agents::relay::quiet("sched-conv", now));
    control
        .call(
            "quiet_schedule",
            json!({"agent": "sched-conv", "schedule": "nightly", "on": false}),
        )
        .unwrap();
    assert!(!vendetta_agents::agents::relay::quiet("sched-conv", now));
    assert!(
        control
            .call(
                "quiet_schedule",
                json!({"agent": "", "schedule": "nightly", "on": true})
            )
            .is_err()
    );
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut stranger = Control::new(host)
        .peer(std::process::id() + 1)
        .supervised(|| false);
    let refused = stranger
        .call(
            "quiet_schedule",
            json!({"agent": "sched-conv", "schedule": "nightly", "on": true}),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused}");
    assert!(!vendetta_agents::agents::relay::quiet("sched-conv", now));
}

/// What keeps a turn quiet is the scheduler's and the owner's alone: another
/// worker over the coordinator's link, an agent's claimed origin, and a
/// process with no terminal are none of them.
#[test]
fn nobody_but_the_scheduler_and_the_owner_keeps_a_turn_quiet() {
    use vendetta_agents::agents::owner::{Gate, Owner};
    use vendetta_agents::agents::prompts::{Origin, OriginKind};
    use vendetta_protocol::rpc::conversation::SendMessage;
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let marks = json!({"agent": "conv", "schedule": "nightly", "on": true});
    // Another worker over the coordinator's link has the owner's rights, and
    // is refused all the same, an owner's worker included; as `set_team_updates` is.
    for linked_owner in [false, true] {
        let mut link = Control::new(host.clone())
            .peer(std::process::id())
            .supervised(|| false)
            .owner(Owner::Always)
            .coordinator_link(true)
            .linked_owner(linked_owner);
        let refused = link.call("quiet_schedule", marks.clone()).unwrap_err();
        assert!(refused.to_string().contains("owner_only"), "{refused}");
    }
    let mut link = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false)
        .owner(Owner::Always)
        .coordinator_link(true);
    let refused = link
        .call("set_team_updates", json!({"on": true}))
        .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused}");
    // A process with no terminal that no scheduler record names is no owner.
    // Detach it into a session of its own so the test's own pty never leaks in.
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut command = std::process::Command::new("sleep");
    command
        .arg("30")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // SAFETY: setsid only leaves the terminal's session; nothing else runs before exec.
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = ChildGuard(command.spawn().unwrap());
    let mut background = Control::new(host.clone())
        .peer(child.0.id())
        .supervised(|| false)
        .owner(Owner::Gate(std::sync::Arc::new(Gate::new(child.0.id()))));
    let refused = background.call("quiet_schedule", marks).unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused}");
    // Only a trusted caller's claimed schedule origin leaves a turn quiet.
    let sent = SendMessage {
        id: "a".into(),
        text: "t".into(),
        require_idle: false,
        origin: Some(Origin::of(OriginKind::Schedule, Some("nightly".into()))),
        ..Default::default()
    };
    assert_eq!(
        background.schedule_sent(&sent),
        None,
        "a background process's"
    );
    let mut linked = Control::new(host.clone())
        .peer(std::process::id())
        .owner(Owner::Always)
        .coordinator_link(true);
    assert_eq!(linked.schedule_sent(&sent), None, "another worker's");
    let _ = &mut linked;
    let worker = Control::new(host.clone()).owner(Owner::Always);
    assert_eq!(worker.schedule_sent(&sent).as_deref(), Some("nightly"));
    let unnamed = SendMessage {
        origin: Some(Origin::of(OriginKind::Schedule, None)),
        ..sent.clone()
    };
    assert_eq!(worker.schedule_sent(&unnamed), None);
    let dictated = SendMessage {
        origin: Some(Origin::of(OriginKind::Dictation, Some("x".into()))),
        ..sent
    };
    assert_eq!(worker.schedule_sent(&dictated), None);
    drop(child);
}

/// Under an id of another's, a message would be taken for one that the agent has.
#[test]
fn only_a_sandboxs_host_gives_a_message_under_an_id() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("given-by-host");
    instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
    let _entered = instance.enter();
    let host = || {
        let socket = dir.path().join("no-tmux");
        vendetta_agents::terminals::terminal::open(Some(socket)).unwrap()
    };
    let send = |control: &mut Control, given: &str| {
        let args = json!({"id": "gone", "text": "words", "given": given});
        let sent = control.call("send_message", args);
        sent.err().map(|error| format!("{error:#}"))
    };
    let id = "0123456789abcdef0123456789abcdef";
    let refused = Some("Only a sandbox's host gives a message under an id".to_owned());
    let mut owner = Control::new(host()).owner(Owner::Always);
    assert_eq!(send(&mut owner, id), refused);
    let mut link = Control::new(host()).owner(Owner::Always).sandbox_link(true);
    assert_eq!(send(&mut link, id), refused, "outside a sandbox");
    instance.set_var(vendetta_protocol::SANDBOX_ENV, "demo");
    assert_eq!(send(&mut owner, id), refused, "its own agents");
    assert_eq!(send(&mut link, "words"), refused);
    // Its agent is gone: nothing was given, and the host hears that.
    assert_ne!(send(&mut link, id), refused);
}

#[test]
fn an_agent_pins_by_its_conversation() {
    let live = json!({"agents": [{"process_key": "proc", "conversation_key": "conv"}]});
    let history = json!({"entries": [{"conversation_key": "past"}]});
    let found = |key: &str| pinned_conversation(key, Some(&live), Some(&history)).unwrap();
    assert_eq!(found("proc").as_deref(), Some("conv"));
    assert_eq!(found("conv").as_deref(), Some("conv"));
    assert_eq!(found("past").as_deref(), Some("past"));
    assert_eq!(found("nowhere"), None);
    assert_eq!(pinned_conversation("proc", None, None).unwrap(), None);
}

#[test]
fn listings_carry_the_first_sight_of_each_conversation() {
    vendetta_layers_testing::serve();
    let mut rows = vec![
        json!({"conversation_key": "conv-a"}),
        json!({"conversation_key": "conv-b"}),
        json!({"process_key": "no-conversation"}),
    ];
    super::agents::mark_created(&mut rows, |row| {
        (row["conversation_key"] == "conv-a").then_some(100)
    });
    assert_eq!(rows[0]["created_ms"], 100);
    assert!(rows[1].get("created_ms").is_none(), "unknown is absent");
    // A later sight, a resume's, keeps the first.
    let mut again = vec![json!({"conversation_key": "conv-a"})];
    super::agents::mark_created(&mut again, |_| Some(999));
    assert_eq!(again[0]["created_ms"], 100);
    // Forgotten, as deleting the conversation does, it is seen anew.
    vendetta_agents::agents::created::update(|created| {
        Ok(vendetta_agents::agents::created::forget(created, |key| {
            key == "conv-a"
        }))
    })
    .unwrap();
    let mut fresh = vec![json!({"conversation_key": "conv-a"})];
    super::agents::mark_created(&mut fresh, |_| Some(999));
    assert_eq!(fresh[0]["created_ms"], 999);
}

/// A resumed conversation's live row is as old as its transcript, not its
/// new process, as its history row is.
#[test]
fn a_live_conversation_was_created_when_its_transcript_was() {
    vendetta_layers_testing::serve();
    let dir = tempfile::tempdir().unwrap();
    let transcript = dir.path().join("session.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let Some(born) =
        vendetta_agents::agents::created::transcript_created(transcript.to_str().unwrap())
    else {
        return; // No creation times on this filesystem.
    };
    let entry: vendetta_agents::agents::history::Entry = serde_json::from_value(json!({
        "boot": "b", "server": "", "pane": "", "tmux_session": "", "provider": "claude",
        "pid": 1, "process_start": "1", "session_id": "resumed",
        "session_file": transcript.to_str().unwrap(), "state": "idle", "updated_ms": 1,
        "title": "", "project": "", "tab": "",
    }))
    .unwrap();
    vendetta_agents::agents::history::save_before_idle_stop(&entry).unwrap();
    // Its process started this boot, after the transcript.
    let boot = vendetta_ui_common::process::boot_id();
    let row = json!({"provider": "claude", "session_id": "resumed",
        "process_key": format!("vendetta:process:v1/{}:{boot}/6:claude/1:1/13:9999999999999", boot.len())});
    assert_eq!(super::agents::live_created(&row), Some(born));
    // No transcript recorded: its process's start, when this boot's.
    let fresh = json!({"provider": "claude", "session_id": "new", "process_key": "bad"});
    assert_eq!(super::agents::live_created(&fresh), None);
}

/// `list_order` and its event read one way: the listings a client's own
/// call has, the fleet's too on a coordinator.
#[test]
fn the_list_order_and_its_event_read_the_same_listings() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    // On one scan: the agents on this machine may change between two.
    control.read(|control| {
        let agents = control.call("list_agents", json!({})).unwrap();
        assert_eq!(
            json!(control.list_reading(ListReading::Agents).unwrap()),
            agents["agents"]
        );
        let history = control
            .call("list_history", json!({"limit": 2000}))
            .unwrap();
        assert_eq!(
            json!(control.list_reading(ListReading::History).unwrap()),
            history["entries"]
        );
    });
}

#[test]
fn the_list_order_holds_live_agents_and_past_conversations_in_the_owners_order() {
    vendetta_layers_testing::serve();
    vendetta_agents::agents::pins::update(|pins| pins.project("web", true, None)).unwrap();
    vendetta_agents::agents::order::update(|order| {
        *order = vec!["b".to_owned(), "a".to_owned()];
        Ok(())
    })
    .unwrap();
    let agents = [
        json!({"conversation_key": "master", "project": "home", "master": true, "created_ms": 1}),
        json!({"conversation_key": "a", "project": "kit", "created_ms": 10, "manager": true}),
        json!({"conversation_key": "b", "project": "kit", "created_ms": 20}),
        json!({"conversation_key": "member", "project": "kit", "created_ms": 30, "managers": ["a"]}),
        json!({"conversation_key": "", "process_key": "loose", "project": "", "created_ms": 5}),
        // Another person's project of the same name is a section of its own.
        json!({"conversation_key": "theirs", "project": "kit", "created_ms": 8, "shared": {"by": "Ana"}}),
    ];
    let history = [
        // Held by a live agent: listed once, live.
        json!({"conversation_key": "a", "project": "kit", "exited": true}),
        json!({"conversation_key": "old", "project": "web", "exited": true, "created_ms": 2}),
    ];
    let list = list_order_of(&agents, &history);
    let shown = serde_json::to_value(&list).unwrap();
    assert_eq!(shown["master"], "master");
    type Rows<'a> = Vec<(&'a str, u64, &'a str)>;
    let sections: Vec<(&str, Rows)> = shown["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| {
            let rows = section["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    (
                        row["key"].as_str().unwrap(),
                        row["depth"].as_u64().unwrap(),
                        row["band"].as_str().unwrap(),
                    )
                })
                .collect();
            (section["project"].as_str().unwrap(), rows)
        })
        .collect();
    assert_eq!(
        sections,
        [
            // A pinned project first; then by newest chat.
            ("web", vec![("old", 0, "exited")]),
            (
                "kit",
                vec![("b", 0, "live"), ("a", 0, "live"), ("member", 1, "live")]
            ),
            ("kit · Ana", vec![("theirs", 0, "live")]),
            ("", vec![("loose", 0, "live")]),
        ],
        "{shown}"
    );
}

/// A fleet's options place every linked worker, and still deny a harness
/// with no login in this worker's sandbox (#528).
#[test]
fn every_placement_denies_a_harness_with_no_login_there() {
    let provider = |id: &str| vendetta_protocol::rpc::agents::LaunchProvider {
        provider: id.to_owned(),
        ..Default::default()
    };
    let mut options = vendetta_protocol::rpc::agents::LaunchChoices {
        providers: vec![provider("codex"), provider("claude")],
        ..Default::default()
    };
    let places = ["host", "shared", "laptop", "laptop/shared"].map(str::to_owned);
    super::agents::placed(&mut options, &places, |places, providers| {
        places
            .iter()
            .filter(|place| place.as_str() == "shared")
            .flat_map(|place| {
                providers
                    .iter()
                    .filter(|provider| **provider == "codex")
                    .map(move |provider| {
                        (
                            place.clone(),
                            (*provider).to_owned(),
                            "login_missing: none".to_owned(),
                        )
                    })
            })
            .collect()
    });
    let denied: Vec<(&str, &str)> = options
        .placement
        .iter()
        .flat_map(|(place, verdicts)| {
            verdicts
                .iter()
                .filter(|(_, verdict)| verdict.reason.is_some())
                .map(move |(provider, _)| (place.as_str(), provider.as_str()))
        })
        .collect();
    assert_eq!(denied, [("shared", "codex")]);
}

#[test]
fn overview_peek_prunes_last_replies_to_seen_keys() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    control.last_replies.insert("kept-conv".into(), 111);
    control.last_replies.insert("kept-id".into(), 222);
    control.last_replies.insert("stale-conv".into(), 333);

    let mut agents = vec![
        vendetta_protocol::rpc::overview::OverviewAgent {
            id: "a-1".into(),
            conversation_key: "kept-conv".into(),
            ..Default::default()
        },
        vendetta_protocol::rpc::overview::OverviewAgent {
            id: "kept-id".into(),
            ..Default::default()
        },
    ];
    control.peek([&mut agents]);

    assert_eq!(agents[0].last_reply_ms, Some(111));
    assert_eq!(agents[1].last_reply_ms, Some(222));
    assert_eq!(control.last_replies.len(), 2);
    assert!(control.last_replies.contains_key("kept-conv"));
    assert!(control.last_replies.contains_key("kept-id"));
    assert!(!control.last_replies.contains_key("stale-conv"));
}

#[test]
fn who_calls_is_answered_the_same_way_by_every_method_that_asks() {
    use vendetta_agents::agents::harness_plugins::await_declared;
    use vendetta_agents::agents::owner::{Gate, Owner};
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let pid = std::process::id();
    let mut control = Control::new(host)
        .peer(pid)
        .supervised(|| false)
        .owner(Owner::Gate(std::sync::Arc::new(Gate::new(pid))));
    let calls = [
        ("caller_identity", json!({})),
        ("delete_agent", json!({"agent": "codex:none"})),
        ("acknowledge_members", json!({"agents": ["codex:none"]})),
        ("release_agents", json!({"agents": ["codex:none"]})),
    ];
    // A worker just started: not known yet, and asked again.
    await_declared(Instant::now() + Duration::from_secs(600));
    for (method, arguments) in &calls {
        let error = control.call(method, arguments.clone()).unwrap_err();
        assert!(
            error.to_string().contains("agents yet"),
            "{method}: {error}"
        );
        assert!(control.take_starting(), "{method}");
    }
    let handle: &dyn vendetta_people::people::handle::Handle = &control;
    assert!(handle.is_owner().is_err());
    assert!(control.take_starting());
    await_declared(Instant::now());
    let caller = control.call("caller_identity", json!({})).unwrap();
    assert_eq!(caller["owner"], true, "no agent runs this test: {caller}");
    assert!(!control.take_starting());
}

/// Another worker asks for a manager as the owner, whom nothing declared stops.
#[test]
fn a_declared_agent_is_refused_to_its_manager_on_another_worker() {
    use vendetta_agents::agents::{bindings, teams};
    vendetta_layers_testing::serve();
    let (dir, instance) = crate::world::worker::folders("declared");
    let _entered = instance.enter();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut link = Control::new(host)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true)
        .linked_owner(true);
    let key = vendetta_protocol::conversation_key("boot", "fixture", 7, "11", "declared");
    let declared = json!([{"folder": "/shop", "id": "writer", "provider": "fixture",
        "cwd": "/shop", "conversation_key": key, "spec": {}}]);
    let declared = serde_json::from_value(declared).unwrap();
    bindings::update(|store| {
        store.agents = declared;
        Ok(())
    })
    .unwrap();
    teams::update(|teams| teams.assign("lead", std::slice::from_ref(&key))).unwrap();
    let answer = link
        .call("delete_agent", json!({"agent": key, "for_manager": true}))
        .unwrap();
    assert_eq!(answer["rejected"], true, "{answer}");
    assert!(
        answer["reason"].as_str().unwrap().contains("declares it"),
        "{answer}"
    );
}

#[test]
fn read_agent_file_requires_owner_even_over_coordinator_link() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut non_owner = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true);
    let refused = non_owner
        .call(
            "read_agent_file",
            json!({"id": "any", "anchor": "x", "path": "/etc/passwd"}),
        )
        .unwrap_err()
        .to_string();
    assert!(refused.starts_with("owner_only:"), "{refused}");

    let mut linked_owner = Control::new(host)
        .peer(std::process::id())
        .supervised(|| false)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true)
        .linked_owner(true);
    let past_owner = linked_owner
        .call(
            "read_agent_file",
            json!({"id": "any", "anchor": "x", "path": "/etc/passwd"}),
        )
        .unwrap_err()
        .to_string();
    assert!(!past_owner.starts_with("owner_only:"), "{past_owner}");

    // Sandbox agent handle is refused with sandbox_unsupported.
    let (_dir2, mut owner_control) = plugin_control(true);
    let sandbox_id =
        owner_control.sandbox_handle(vendetta_people::people::sandboxes::route::Target {
            sandbox: "box".into(),
            key: "k".into(),
            history: false,
        });
    let sandboxed = owner_control
        .call(
            "read_agent_file",
            json!({"id": sandbox_id, "anchor": "x", "path": "/tmp/doc.md"}),
        )
        .unwrap_err()
        .to_string();
    assert!(sandboxed.starts_with("sandbox_unsupported:"), "{sandboxed}");
}

/// A handle of a sandbox's agent reaches its sandbox for the owner alone; the
/// sandbox here does not run, which is all the owner hears.
#[test]
fn a_sandbox_agents_image_and_page_are_the_owners_to_read() {
    vendetta_layers_testing::serve();
    let state = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("sandbox files");
    instance.set_var("XDG_STATE_HOME", state.path());
    instance.run(|| {
        let folder = vendetta_protocol_rt::state_directory();
        std::fs::create_dir_all(&folder).unwrap();
        vendetta_people::people::sandboxes::projects::update(&folder, |projects| {
            *projects = serde_json::from_value(json!({
                "demo": {"repo": folder.join("demo"), "origin": "existing", "created_ms": 0},
                "demo--x": {"repo": folder.join("x"), "origin": "existing", "created_ms": 0}
            }))?;
            Ok(())
        })
        .unwrap();
        vendetta_people::people::sandboxes::link::start(None, Box::new(|_| {}));
        // Its name here would be that of a page of the other sandbox.
        let (_dir, mut control) = plugin_control(true);
        let id = control.sandbox_handle(vendetta_people::people::sandboxes::route::Target {
            sandbox: "demo".into(),
            key: vendetta_protocol::process_key("inside", "claude", 7, "11"),
            history: false,
        });
        let taken = control.call("read_agent_page", json!({"id": id, "page": "x--plan"}));
        let taken = taken.unwrap_err().to_string();
        assert!(taken.starts_with("page_taken: "), "{taken}");
        for (method, file) in [
            ("read_agent_file_image", json!({"path": "/tmp/shot.png"})),
            ("read_agent_page", json!({"page": "plan"})),
        ] {
            let read = |owner| {
                let (_dir, mut control) = plugin_control(owner);
                let mut args = file.clone();
                args["id"] = json!(control.sandbox_handle(
                    vendetta_people::people::sandboxes::route::Target {
                        sandbox: "demo".into(),
                        key: vendetta_protocol::process_key("inside", "claude", 7, "11"),
                        history: false,
                    }
                ));
                control.call(method, args).unwrap_err().to_string()
            };
            let refused = read(false);
            assert!(refused.starts_with("owner_only: "), "{method}: {refused}");
            let unreached = read(true);
            assert!(unreached.starts_with("sandbox_un"), "{method}: {unreached}");
        }
    });
}

#[test]
fn a_tool_calls_output_is_the_owners_to_read_not_an_agents_nor_another_workers() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let args = json!({"conversation_key": "claude:none", "key": "kaaaaaaaaaaaa"});
    // Another worker that is not the owner's, over the coordinator's link.
    let mut other = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true);
    let refused = other
        .call("read_agent_tool", args.clone())
        .unwrap_err()
        .to_string();
    assert!(refused.starts_with("owner_only:"), "{refused}");
    // An agent of this worker's: no owner gate lets it through.
    let mut agent = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false);
    let refused = agent
        .call("read_agent_tool", args.clone())
        .unwrap_err()
        .to_string();
    assert!(refused.starts_with("owner_only:"), "{refused}");
    // The owner's worker over the link, and a plugin this worker supervises
    // (the app), get an answer: a conversation not known has no detail.
    let mut linked_owner = Control::new(host)
        .peer(std::process::id())
        .supervised(|| false)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true)
        .linked_owner(true);
    let past = linked_owner.call("read_agent_tool", args.clone());
    assert!(
        past.as_ref().map_or_else(
            |error| !error.to_string().starts_with("owner_only:"),
            |_| true
        ),
        "{past:?}"
    );
    let (_dir, mut app) = plugin_control(true);
    let answer = app.call("read_agent_tool", args).unwrap();
    assert!(answer["detail"].is_null(), "{answer}");
}

#[test]
fn an_agents_background_jobs_are_the_owners_to_read() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let args = json!({"conversation_key": "claude:none", "job": "b1"});
    // An agent of this worker's, and another worker that is not the owner's.
    let mut agent = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false);
    let mut other = Control::new(host)
        .peer(std::process::id())
        .supervised(|| false)
        .owner(vendetta_agents::agents::owner::Owner::Always)
        .coordinator_link(true);
    for control in [&mut agent, &mut other] {
        let refused = control
            .call("read_agent_jobs", args.clone())
            .unwrap_err()
            .to_string();
        assert!(refused.starts_with("owner_only:"), "{refused}");
    }
    // The app gets an answer: an agent that isn't running has no jobs.
    let (_dir, mut app) = plugin_control(true);
    let answer = app.call("read_agent_jobs", args).unwrap();
    assert_eq!(answer, json!({"jobs": []}));
    // A job is named by its id; what can't be one is refused.
    for job in ["", "a\nb", &"a".repeat(129)] {
        let args = json!({"conversation_key": "claude:none", "job": job});
        app.call("read_agent_jobs", args).unwrap_err();
    }
    app.call(
        "read_agent_jobs",
        json!({"conversation_key": "claude:none", "path": "/etc/hosts"}),
    )
    .unwrap_err();
}

#[test]
fn over_the_coordinators_link_only_an_owners_worker_is_the_owner_for_a_tool_call() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let link = |linked_owner: bool| {
        Control::new(host.clone())
            .peer(std::process::id())
            .supervised(|| false)
            .owner(vendetta_agents::agents::owner::Owner::Always)
            .coordinator_link(true)
            .linked_owner(linked_owner)
    };
    // Every link has the owner's rights here: who is behind it decides.
    let refused = link(false).require_linked_owner("read_agent_tool");
    assert!(
        refused.unwrap_err().to_string().starts_with("owner_only:"),
        "a worker that is not the owner's passed"
    );
    link(true).require_linked_owner("read_agent_tool").unwrap();
    // Not over the link: the owner's check as any call has it.
    let agent = Control::new(host.clone())
        .peer(std::process::id())
        .supervised(|| false);
    assert!(agent.require_linked_owner("read_agent_tool").is_err());
    let owner = Control::new(host).owner(vendetta_agents::agents::owner::Owner::Always);
    owner.require_linked_owner("read_agent_tool").unwrap();
}

#[test]
fn preempted_send_returns_busy_before_typing_into_pane() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use vendetta_agents::agents::discovery::Agent;
    use vendetta_agents::agents::screen_input::{Busy, lock_pane, stop_lock_pane_within};
    use vendetta_agents::terminals::terminal::{Input, Pane, Terminal};

    /// Its flag: whether its screen can be read.
    struct PreemptDuringCapture(Pane, bool);

    impl Terminal for PreemptDuringCapture {
        fn socket(&self) -> &std::path::Path {
            std::path::Path::new("/tmp/t.sock")
        }
        fn server_key(&self) -> Result<String> {
            unreachable!()
        }
        fn panes(&self) -> Result<Vec<Pane>> {
            unreachable!()
        }
        fn sessions(&self) -> Result<(String, Vec<vendetta_agents::terminals::terminal::Session>)> {
            unreachable!()
        }
        fn capture(&self, _: &Pane, _: u32) -> Result<String> {
            anyhow::ensure!(self.1, "cannot be read");
            // Simulate an owner Stop arriving in the gap during `before()`.
            assert_eq!(
                stop_lock_pane_within(&self.0, Duration::from_millis(1)).err(),
                Some(Busy)
            );
            Ok("screen".into())
        }
        fn screen(&self, _: &Pane) -> Result<vendetta_agents::terminals::terminal::Screen> {
            unreachable!()
        }
        fn input_activity(&self, _: &str, _: &str, _: &Pane) -> Result<String> {
            unreachable!()
        }
        fn input_revisions(&self) -> String {
            unreachable!()
        }
        fn pin(&self, _: &Pane) -> Result<Box<dyn Input>> {
            unreachable!()
        }
        fn launch_project(
            &self,
            _: &vendetta_agents::terminals::terminal::LaunchDestination<'_>,
        ) -> Result<String> {
            unreachable!()
        }
        fn place(
            &self,
            _: &str,
            _: vendetta_agents::terminals::terminal::LaunchDestination<'_>,
            _: &[&str],
        ) -> Result<vendetta_agents::terminals::terminal::LaunchReceipt> {
            unreachable!()
        }
        fn master_receipt(
            &self,
            _: &vendetta_agents::terminals::terminal::TerminalRef,
        ) -> Result<vendetta_agents::agents::master_start::Receipt> {
            unreachable!()
        }
    }

    struct PanicOnSubmit(Arc<AtomicBool>);
    impl Input for PanicOnSubmit {
        fn submit(&self, _: &str) -> Result<()> {
            self.0.store(true, Ordering::SeqCst);
            panic!("submit must not be called once Stop preempted the lock");
        }
        fn key(&self, _: vendetta_agents::terminals::terminal::KeyPress) -> Result<()> {
            Ok(())
        }
        fn paste(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    vendetta_layers_testing::serve();
    let pane = Pane {
        server: "/tmp/t.sock,1,1,boot".into(),
        session: "$0".into(),
        session_name: "work".into(),
        managed_project: None,
        attached: false,
        activity: 0,
        window: "@0".into(),
        window_index: 0,
        window_name: "agy".into(),
        window_active: true,
        id: "%99".into(),
        index: 0,
        active: true,
        pid: 1,
        command: "agy".into(),
        title: "agy".into(),
        title_fixed: false,
        cwd: "/tmp".into(),
        dead: false,
        program: None,
        agents: Vec::new(),
    };
    let agent: Agent = serde_json::from_value(json!({
        "provider": vendetta_layers_testing::SCREENED, "title": "", "pid": 1, "session_id": "", "state": "idle",
        "question_pending": false, "detail": "", "updated_ms": 1, "source": "hook", "cwd": "/tmp"
    }))
    .unwrap();
    let lock = lock_pane(&pane).unwrap();
    let submitted = Arc::new(AtomicBool::new(false));
    let target = PanicOnSubmit(submitted.clone());
    // Stop arrives while `before()` runs in the gap before `target.submit`.
    let result = super::conversation::submit_guarded_with(
        || {
            assert_eq!(
                stop_lock_pane_within(&pane, Duration::from_millis(1)).err(),
                Some(Busy)
            );
            Ok(None)
        },
        &target,
        "hello",
        Some(&lock),
        |_| unreachable!("confirm must not run when preempted before submit"),
    );
    assert_eq!(result.unwrap_err(), InputBlockReason::Busy);
    assert!(!submitted.load(Ordering::SeqCst));
    // A screen that could not be read right before typing refuses it too.
    let unread = super::conversation::submit_guarded_with(
        || Err(anyhow::anyhow!("cannot be read").context(InputBlockReason::ScreenUnread)),
        &target,
        "hello",
        None,
        |_| unreachable!("confirm must not run when nothing was typed"),
    );
    assert_eq!(unread.unwrap_err(), InputBlockReason::ScreenUnread);
    assert!(!submitted.load(Ordering::SeqCst));
    // And an already-preempted `submit_guarded` also refuses Busy before typing.
    let via_guarded = super::conversation::submit_guarded(
        &agent,
        Some(&pane),
        &PreemptDuringCapture(pane.clone(), true),
        &target,
        ("hello", None),
        Some(&lock),
        (&vendetta_agents::agents::discovery::Runs::Itself, false),
    );
    assert_eq!(via_guarded.unwrap_err(), InputBlockReason::Busy);
    assert!(!submitted.load(Ordering::SeqCst));
    let unread = super::conversation::submit_guarded(
        &agent,
        Some(&pane),
        &PreemptDuringCapture(pane.clone(), false),
        &target,
        ("hello", None),
        None,
        (&vendetta_agents::agents::discovery::Runs::Itself, false),
    );
    assert_eq!(unread.unwrap_err(), InputBlockReason::ScreenUnread);
    assert!(!submitted.load(Ordering::SeqCst));
}

/// A terminal, and its input: a question covers its prompt from the look
/// numbered `opens` on, where a paste is lost and Enter picks an answer. The
/// looks in `unread` cannot read its screen.
#[derive(Clone)]
struct Asking(std::sync::Arc<std::sync::Mutex<Prompting>>);

struct Prompting {
    looks: usize,
    opens: usize,
    unread: std::ops::Range<usize>,
    prompt: String,
    did: Vec<String>,
    /// What fails when it is typed.
    fails: &'static str,
}

fn menu() -> vendetta_harness::native::Blocker {
    vendetta_harness::native::Blocker::Unknown {
        text: "Select Model".into(),
    }
}

impl Asking {
    fn new(opens: usize, prompt: &str) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(Prompting {
            looks: 0,
            opens,
            unread: 0..0,
            prompt: prompt.into(),
            did: Vec::new(),
            fails: "",
        })))
    }

    fn unread(self, looks: std::ops::Range<usize>) -> Self {
        self.0.lock().unwrap().unread = looks;
        self
    }

    fn fails(self, typed: &'static str) -> Self {
        self.0.lock().unwrap().fails = typed;
        self
    }

    fn holds(&self, text: &str) -> Result<Option<vendetta_harness::native::Holds>> {
        use vendetta_harness::native::Holds;
        let mut its = self.0.lock().unwrap();
        its.looks += 1;
        if its.unread.contains(&its.looks) {
            return Err(anyhow::anyhow!("cannot be read").context(InputBlockReason::ScreenUnread));
        }
        if its.looks >= its.opens {
            return Ok(Some(Holds::View(menu())));
        }
        if its.prompt.is_empty() {
            return Ok(Some(Holds::Empty));
        }
        Ok(Some(if its.prompt == text {
            Holds::Text
        } else {
            Holds::Draft {
                command: false,
                starts: if text.starts_with(&its.prompt) {
                    its.prompt.len()
                } else {
                    0
                },
            }
        }))
    }

    /// What typing `text` there answers, and all that was typed.
    fn takes(&self, text: &str, shows: impl Fn() -> bool) -> (String, Vec<String>) {
        self.takes_asked(text, shows, false)
    }

    /// The same, its title saying whether it `asks` its owner.
    fn takes_asked(
        &self,
        text: &str,
        shows: impl Fn() -> bool,
        asks: bool,
    ) -> (String, Vec<String>) {
        let holds = |text: &str| self.holds(text);
        let took =
            super::conversation::submit_seen(self, text, None, holds, (shows, || asks), false);
        let said = match took {
            Ok(Ok(())) => "sent".to_owned(),
            Ok(Err(error)) => error.to_string(),
            Err(reason) => format!("{reason:?}"),
        };
        (said, self.0.lock().unwrap().did.clone())
    }
}

impl vendetta_agents::terminals::terminal::Input for Asking {
    fn submit(&self, _: &str) -> Result<()> {
        panic!("Enter went unseen")
    }
    fn key(&self, key: vendetta_agents::terminals::terminal::KeyPress) -> Result<()> {
        let mut its = self.0.lock().unwrap();
        its.did.push(key.key);
        ensure!(its.did.last().unwrap() != its.fails, "lost");
        its.prompt.clear();
        Ok(())
    }
    fn paste(&self, text: &str) -> Result<()> {
        let mut its = self.0.lock().unwrap();
        its.did.push(text.into());
        ensure!(text != its.fails, "lost");
        if its.looks < its.opens {
            its.prompt.push_str(text);
        }
        Ok(())
    }
}

/// What typing a command waits out, in a test's time.
fn typing_quickly() -> vendetta_instance::Entered {
    typing_within("200", "300")
}

/// The same where all that is waited for comes: ceilings a busy machine does not reach.
fn typing_unhurried() -> vendetta_instance::Entered {
    typing_within("60000", "60000")
}

fn typing_within(taken: &str, entered: &str) -> vendetta_instance::Entered {
    let instance = vendetta_instance::Instance::new("typing");
    for (timer, ms) in [("TAKEN", taken), ("ENTERED", entered), ("SWITCHING", "20")] {
        instance.set_var(&format!("VENDETTA_TEST_{timer}_MS"), ms);
    }
    instance.enter()
}

/// Whenever a question opens in the terminal, Enter never answers it: before
/// the text is typed nothing is, and after that it stays unsent.
#[test]
fn enter_never_goes_to_a_question_that_opened_as_a_command_was_typed() {
    let _entered = typing_quickly();
    let shows = || true;
    assert_eq!(
        Asking::new(9, "").takes(" /status\n", shows),
        ("sent".into(), vec!["/status".into(), "enter".into()])
    );
    let nothing = Vec::<String>::new();
    let held = format!("{:?}", InputBlockReason::TerminalPrompt);
    assert_eq!(
        Asking::new(1, "").takes("/status", shows),
        (held, nothing.clone())
    );
    // Looked at before the paste, then until it stands there, then once more.
    for opens in 2..4 {
        let (said, did) = Asking::new(opens, "").takes("/status", shows);
        assert!(said.starts_with("Not sent"), "{opens}: {said}");
        assert_eq!(did, ["/status"], "{opens}");
    }
    // An MCP server's form comes with no wait, so between the last look and the
    // Enter too: never told as sent. A command opens its own.
    for (text, asks, sent) in [
        ("go on", false, false),
        ("/home/me/app/log says why", false, false),
        ("/compact", true, false),
        ("/compact", false, true),
    ] {
        let (said, did) = Asking::new(4, "").takes_asked(text, shows, asks);
        assert_eq!(said == "sent", sent, "{text}: {said}");
        assert!(
            sent || said.contains("Enter may have answered it"),
            "{said}"
        );
        assert_eq!(did.last().unwrap(), "enter");
    }
    let draft = Asking::new(9, "half a message").takes("/status", shows);
    let half = format!("{:?}", InputBlockReason::TerminalDraft);
    assert_eq!(draft, (half, nothing.clone()), "a draft is left alone");
    let unknown = format!("{:?}", InputBlockReason::ConversationUnknown);
    assert_eq!(
        Asking::new(9, "").takes("/status", || false),
        (unknown, nothing)
    );
    // Its terminal turns to another conversation as it is pasted.
    let asked = std::cell::Cell::new(0);
    let leaves = || asked.replace(asked.get() + 1) == 0;
    let (said, did) = Asking::new(9, "").takes("/status", leaves);
    assert!(said.starts_with("Not sent"), "{said}");
    assert_eq!(did, ["/status"]);
    // Shown again, its prompt holds the paste alone: taken back, nothing went,
    // and the message can be sent again.
    let asked = std::cell::Cell::new(0);
    let returns = || asked.replace(asked.get() + 1) != 1;
    let (said, did) = Asking::new(99, "").takes("/status", returns);
    assert_eq!(said, format!("{:?}", InputBlockReason::TerminalUnknown));
    assert!(
        did[1..].iter().all(|key| key == "u" || key == "k"),
        "{did:?}"
    );
    // The path of an image would be taken for the image.
    for (text, first, rest) in [
        ("/tmp/shot.png", "/tmp/shot.pn", "g"),
        ("shot.png", "shot.pn", "g "),
        ("'/tmp/a shot.png'", "'/tmp/a shot.png", "' "),
        ("/tmp/a\\ shot.png", "/tmp/a\\ shot.pn", "g "),
    ] {
        let (said, did) = Asking::new(9, "").takes(text, shows);
        assert_eq!(said, "sent", "{text}");
        assert_eq!(did, [first, rest, "enter"], "{text}");
    }
    let (_, did) = Asking::new(9, "").takes("read a/b.png, please", shows);
    assert_eq!(did[0], "read a/b.png, please ");
    // A space ends what a list under the prompt would complete.
    for text in ["see @src", "@src", "/review it", "over\\"] {
        let (said, did) = Asking::new(9, "").takes(text, shows);
        assert_eq!((said.as_str(), &did[0]), ("sent", &format!("{text} ")));
    }
}

/// A paste or an Enter that fails may have reached the terminal: it says so, and
/// the next send looks for what is left.
#[test]
fn typing_that_fails_never_passes_for_nothing_typed() {
    let _entered = typing_quickly();
    for (text, fails, says) in [
        ("/status", "enter", "The terminal did not take"),
        ("/status", "/status", "Not sent"),
        ("/tmp/shot.png", "g", "Not sent"),
    ] {
        let (said, _) = Asking::new(99, "").fails(fails).takes(text, || true);
        assert!(said.starts_with(says), "{text} {fails}: {said}");
    }
}

/// A screen that cannot be read is neither an empty prompt, nor one holding the
/// command, nor one that took it.
#[test]
fn an_unread_screen_never_passes_for_what_a_command_waits_to_see() {
    let types = |looks| {
        let (said, did) = Asking::new(99, "").unread(looks).takes("/status", || true);
        (said, did.len())
    };
    let hurried = typing_quickly();
    let unread = format!("{:?}", InputBlockReason::ScreenUnread);
    assert_eq!(types(1..99), (unread, 0));
    // Looked at before the paste, until it stands there, once more, then
    // twice for its going after Enter.
    for from in 2..4 {
        let (said, typed) = types(from..99);
        assert!(said.starts_with("Not sent"), "{from}: {said}");
        assert_eq!(typed, 1, "{from}: no Enter");
    }
    drop(hurried);
    // The paste is seen at once; only what comes after Enter is waited out.
    let hurried = typing_within("200", "60000");
    for from in 4..6 {
        let (said, typed) = types(from..999);
        assert!(
            said.contains("whether it runs is not known"),
            "{from}: {said}"
        );
        assert_eq!(typed, 2, "{from}");
    }
    drop(hurried);
    // One missed look is looked again.
    let _unhurried = typing_unhurried();
    for missed in [1, 2, 4, 5] {
        assert_eq!(types(missed..missed + 1), ("sent".into(), 2), "{missed}");
    }
}

/// The routers delete the chats it names, and the Changes page closes their changes.
#[test]
fn deletions_list_leaves_out_a_conversation_that_ran_again() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let entry = serde_json::from_value(json!({"boot": "earlier", "server": "", "pane": "",
        "tmux_session": "", "provider": "fixture", "pid": 42, "process_start": "99",
        "session_id": "used", "state": "idle", "detail": "", "updated_ms": 1, "title": "",
        "project": "", "tab": "", "cwd": "", "session_file": ""}))
    .unwrap();
    let folder = vendetta_agents::agents::lifecycle::directory();
    let made = vendetta_agents::agents::lifecycle::prepare(&folder, &[(entry, vec![])]).unwrap();
    let mut listed = |id: &str| {
        let requests = control.call_local("deletions_list", json!({})).unwrap()["requests"].clone();
        requests
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["id"] == id)
    };
    let id = &made[0].id;
    assert!(listed(id));
    let path = folder.join(format!("lifecycle/{id}.json"));
    let mut request: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    request["ran_again"] = json!(true);
    let changed = path.with_extension("tmp");
    std::fs::write(&changed, request.to_string()).unwrap();
    std::fs::set_permissions(
        &changed,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    std::fs::rename(changed, path).unwrap();
    assert!(!listed(id));
}

#[test]
fn deletions_list_skips_requests_when_since_matches_generation() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let first = control.call("deletions_list", json!({})).unwrap();
    let generation = first["generation"].as_u64().unwrap();
    assert!(first["requests"].is_array());
    assert!(first.get("unchanged").is_none());

    let unchanged = control
        .call("deletions_list", json!({"since": generation}))
        .unwrap();
    assert_eq!(unchanged["generation"], generation);
    assert_eq!(unchanged["unchanged"], true);
    assert!(unchanged.get("requests").is_none());

    let mismatched = control
        .call("deletions_list", json!({"since": generation + 1}))
        .unwrap();
    assert_eq!(mismatched["generation"], generation);
    assert!(mismatched["requests"].is_array());
    assert!(mismatched.get("unchanged").is_none());
}

#[test]
fn deletions_list_never_answers_unchanged_after_worker_restart() {
    let first_gen = vendetta_instance::Instance::new("worker-1").run(|| {
        vendetta_layers_testing::serve();
        let (_dir, mut control) = plugin_control(true);
        let first = control.call("deletions_list", json!({})).unwrap();
        first["generation"].as_u64().unwrap()
    });
    vendetta_instance::Instance::new("worker-2").run(|| {
        vendetta_layers_testing::serve();
        let (_dir, mut control) = plugin_control(true);
        // Cold miss after worker restart with the old worker's generation must
        // return full requests and a new generation, never `unchanged: true`.
        let restarted = control
            .call("deletions_list", json!({"since": first_gen}))
            .unwrap();
        let second_gen = restarted["generation"].as_u64().unwrap();
        assert_ne!(second_gen, first_gen);
        assert!(restarted["requests"].is_array());
        assert!(restarted.get("unchanged").is_none());
    });
}

/// A whole history asked again while nothing it was read from changed is the
/// text sent last; a change anywhere the worker reports builds it again.
#[test]
fn a_whole_history_asked_again_unchanged_is_sent_as_it_was() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    let asked = |control: &mut Control, arguments: Value| {
        control.read_wire("list_history", arguments).unwrap();
        control
            .take_raw_reply()
            .expect("a history goes out as text")
    };
    let first = asked(&mut control, json!({"limit": 2000}));
    // A chat's notes are read, which changes nothing.
    for method in ["chat_people", "person_notes"] {
        let _ = control.call(method, json!({"conversation_key": "conversation-a"}));
    }
    let again = asked(&mut control, json!({"limit": 2000}));
    assert!(
        Arc::ptr_eq(&first, &again),
        "the same answer, not built again"
    );
    assert!(!Arc::ptr_eq(
        &first,
        &asked(&mut control, json!({"limit": 5}))
    ));
    bump_state_generation();
    let changed = asked(&mut control, json!({"limit": 5}));
    assert!(!Arc::ptr_eq(&again, &changed));
    assert_eq!(*first, *again);
}

/// A connection idle past a minute lets go of the history text it kept; its
/// next read builds it again.
#[test]
fn an_idle_connection_lets_go_of_its_history_text() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(false);
    control.read_wire("list_history", json!({})).unwrap();
    let sent = control
        .take_raw_reply()
        .expect("a history goes out as text");
    assert_eq!(Arc::strong_count(&sent), 2, "kept for the next read");
    control.release_idle();
    assert_eq!(Arc::strong_count(&sent), 1, "let go once idle");
    control.read_wire("list_history", json!({})).unwrap();
    // Not compared as text: the agents on this machine may have changed between.
    let again = control.take_raw_reply().unwrap();
    assert!(!Arc::ptr_eq(&sent, &again), "built again");
}

/// A method that answers with kept text gives a caller building on it, such
/// as the peers route merging other people's agents into `overview`, its
/// value: the text never stands in for what that caller then answers.
#[test]
fn a_kept_text_answer_reaches_a_caller_building_on_it_as_its_value() {
    vendetta_layers_testing::serve();
    let (_dir, mut control) = plugin_control(true);
    let first = control.call_local("deletions_list", json!({})).unwrap();
    assert!(first["requests"].is_array(), "{first}");
    let again = control.call_local("deletions_list", json!({})).unwrap();
    assert_eq!(first, again);
    assert!(
        control.take_raw_reply().is_none(),
        "no text left to send in place of the caller's answer"
    );
    // As the worker serving a person's link asks it, through the handle.
    let handle: &mut dyn vendetta_agents::agents::handle::Handle = &mut control;
    assert_eq!(handle.call("deletions_list", json!({})).unwrap(), first);
    assert_eq!(handle.call("deletions_list", json!({})).unwrap(), first);
    assert!(
        control.take_raw_reply().is_none(),
        "no text left to send in place of the handle's answer"
    );
}

#[test]
fn a_write_scans_afresh_where_a_read_reuses_the_shared_scan() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let shared = SharedScan::default();
    let open = || {
        let host =
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
        Control::new(host).sharing_scans(shared.clone())
    };
    open()
        .read(|control| control.call("list_agents", json!({})))
        .unwrap();
    let opens = |scan: &dyn Fn(&mut Control)| {
        let mut control = open();
        let before = vendetta_protocol_rt::process::opens();
        scan(&mut control);
        vendetta_protocol_rt::process::opens() - before
    };
    assert_eq!(
        opens(&|control| {
            control.read(|control| control.snapshot()).unwrap();
        }),
        0,
        "a read reuses the scan just taken"
    );
    assert!(
        opens(&|control| {
            control.snapshot().unwrap();
        }) > 0,
        "a write's state guard read a scan from before it"
    );
}

#[test]
fn previous_agent_moves_a_client_so_it_scans_afresh() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let shared = SharedScan::default();
    let open = || {
        let host =
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
        Control::new(host).sharing_scans(shared.clone())
    };
    open()
        .read(|control| control.call("list_agents", json!({})))
        .unwrap();
    let mut control = open();
    let before = vendetta_protocol_rt::process::opens();
    control
        .call("previous_agent", json!({"viewport": null}))
        .unwrap();
    assert!(
        vendetta_protocol_rt::process::opens() - before > 0,
        "previous_agent chose from a scan from before it, which may name a pane since closed"
    );
}

/// After Escape only the owner's own words go on from there: never an agent's,
/// a schedule's, another person's, a script's, a plugin's, or what the worker
/// sends itself; and the same here as on the worker or sandbox it is relayed to,
/// and for a new agent's first message, which goes with the owner's rights.
#[test]
fn only_the_owners_own_message_is_entered_after_escape() {
    use super::conversation::prompts::owners_own;
    use vendetta_agents::agents::owner::Owner;
    use vendetta_agents::agents::prompts::{Origin, OriginKind};
    let control = || plugin_control(false).1;
    let owner = || control().peer(std::process::id()).owner(Owner::Always);
    let link = |linked| owner().coordinator_link(true).linked_owner(linked);
    let plugin = |relays: bool| {
        let (_dir, control) = plugin_control(true);
        control
            .peer(std::process::id())
            .relays_owner(move || relays)
    };
    let person = || {
        let mut control = owner();
        control.speak_for(Some(Origin::of(OriginKind::Person, Some("Ana".into()))));
        control
    };
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let script = || {
        let gate = vendetta_agents::agents::owner::Gate::new(pid);
        control().peer(pid).owner(Owner::Gate(gate.into()))
    };
    let of = |kind| Some(Origin::of(kind, Some("name".into())));
    let own = Some(Origin::owner());
    for (what, mut control, origin, is) in [
        ("the owner's terminal", owner(), None, true),
        ("their app", plugin(true), None, true),
        (
            "their app, from another worker",
            link(true),
            own.clone(),
            true,
        ),
        ("a plugin", plugin(false), None, false),
        ("a schedule", owner(), of(OriginKind::Schedule), false),
        (
            "an agent of another worker",
            link(true),
            of(OriginKind::Agent),
            false,
        ),
        ("a link that does not say", link(true), None, false),
        ("someone else's worker", link(false), own.clone(), false),
        (
            "a sandbox's host for an agent",
            owner().sandbox_link(true),
            of(OriginKind::Agent),
            false,
        ),
        (
            "a sandbox's host for the owner",
            owner().sandbox_link(true),
            own,
            true,
        ),
        ("a person it is shared with", person(), None, false),
        (
            "a script without a terminal, an agent's detached one too",
            script(),
            None,
            false,
        ),
        (
            "the worker itself",
            control().owner(Owner::Always),
            None,
            false,
        ),
    ] {
        let got = owners_own(&mut control, "send_message", origin.as_ref());
        assert_eq!(got.unwrap_or(false), is, "{what}");
        // A new agent's first message says no origin of its own.
        if origin.is_none() {
            let first = control.sending_first();
            let owners = first.is_ok_and(|first| first.is_owner().unwrap());
            assert_eq!(owners, is, "{what}, a first message");
        }
        let claim = origin.map(|origin| json!(origin));
        let Ok(sent) = control.origin_for_sandbox(claim) else {
            assert!(!is, "{what}");
            continue;
        };
        assert_eq!(sent["kind"] == "owner", is, "{what}: {sent}");
        let sent: Origin = serde_json::from_value(sent).unwrap();
        for (route, mut there) in [
            ("another worker", link(true)),
            ("a sandbox", owner().sandbox_link(true)),
        ] {
            let got = owners_own(&mut there, "send_message", Some(&sent));
            assert_eq!(got.unwrap(), is, "{what}, relayed to {route}");
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
