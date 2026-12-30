//! Tests for agent history tracking, matching, and persistence.

use super::*;
use std::time::{Duration, SystemTime};
use vendetta_protocol::{State, pane::same_server};

#[test]
fn an_agent_gone_since_the_scan_is_neither_live_nor_observed() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let found = Discovered::outside_tmux(crate::agents::discovery::Agent {
        provider: "claude".parse().unwrap(),
        title: String::new(),
        pid: u32::MAX,
        session_id: "gone".into(),
        state: State::Unknown,
        question_pending: false,
        detail: "Its native integration is unavailable".into(),
        updated_ms: 1,
        source: "hook".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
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
    });
    let now = chrono::Utc::now().timestamp_millis();
    assert!(refresh_from(dir.path(), &[], &[found], 10, now).is_empty());
    assert!(load(dir.path(), now).is_empty());
}

#[test]
fn an_observation_without_a_start_time_never_stands_for_its_conversation() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut exact = entry();
    exact.state = State::Unknown;
    append(dir.path(), "observed", &exact).unwrap();
    // The same moment observed again once the process had gone, its
    // journal newer.
    let mut startless = exact.clone();
    startless.process_start.clear();
    age_journals(dir.path());
    append(dir.path(), "observed", &startless).unwrap();
    let listed = refresh_from(dir.path(), &[], &[], 10, exact.updated_ms);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].exited);
    assert_eq!(listed[0].process_start, "99");
    let notifications = dir.path().join("notifications");
    fs::create_dir(&notifications).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&notifications, fs::Permissions::from_mode(0o700)).unwrap();
    let entries = [(listed[0].clone(), Vec::new())];
    let requests = crate::agents::lifecycle::prepare(&notifications, &entries).unwrap();
    assert_eq!(requests.len(), 1);
}

#[test]
fn agents_outside_tmux_are_live_history_entries() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let pid = std::process::id();
    let found = Discovered::outside_tmux(crate::agents::discovery::Agent {
        provider: "codex".parse().unwrap(),
        title: String::new(),
        pid,
        session_id: "outside".into(),
        state: State::Idle,
        question_pending: false,
        detail: "Ready".into(),
        updated_ms: 1,
        source: "hook".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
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
    });
    let entries = refresh_from(dir.path(), &[], &[found], 10, 2);
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].exited);
    assert!(entries[0].server.is_empty() && entries[0].pane.is_empty());
    assert_eq!(entries[0].boot, boot_id());
}

/// An agent is listed before it names its conversation. One that ends before anybody asks for the
/// history is in it all the same by the conversation a later listing named.
#[test]
fn a_listing_records_the_conversation_an_agent_named_since_the_last() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let pid = std::process::id();
    let start = crate::agents::discovery::process_start(pid);
    let key = vendetta_protocol::process_key(boot_id(), "codex", pid, &start);
    let listed = |session: &str, updated_ms| {
        let found = Discovered::outside_tmux(crate::agents::discovery::Agent {
            provider: "codex".parse().unwrap(),
            title: String::new(),
            pid,
            session_id: session.into(),
            state: State::Idle,
            question_pending: false,
            detail: "Ready".into(),
            updated_ms,
            source: "hook".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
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
        });
        sight_in(
            dir.path(),
            [(key.as_str(), session)].into_iter(),
            &[],
            &[found],
        );
        let name = observation_of("codex", pid, &start);
        let entries = read_journal(&dir.path().join(format!("{name}.json"))).unwrap();
        let sessions = entries.into_iter().map(|entry| entry.session_id);
        sessions.collect::<Vec<_>>()
    };
    assert_eq!(listed("", 1), [""]);
    assert_eq!(listed("first", 2), ["", "first"]);
    // Only a conversation is recorded so, not each change of its state.
    assert_eq!(listed("first", 3), ["", "first"]);
    assert_eq!(listed("second", 4), ["", "first", "second"]);
    assert_eq!(listed("first", 5), ["", "first", "second", "first"]);
}

#[test]
fn history_lock_release_does_not_wait_for_inherited_descriptors() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let file = fs::File::open(dir.path()).unwrap();
    file.lock().unwrap();
    let inherited = file.try_clone().unwrap();
    let guard = Lock(file);
    let contender = fs::File::open(dir.path()).unwrap();
    assert!(contender.try_lock().is_err());
    drop(guard);
    contender.try_lock().unwrap();
    contender.unlock().unwrap();
    drop(inherited);
}

#[test]
fn managed_ownership_survives_sparse_final_metadata_only_for_exact_process_location() {
    let mut owned = entry();
    owned.managed = true;
    let mut final_hook = owned.clone();
    final_hook.managed = false;
    final_hook.fill_metadata(&owned);
    assert!(final_hook.managed);
    for field in [
        "server",
        "provider",
        "pid",
        "start",
        "pane",
        "session",
        "conversation",
    ] {
        let mut other = owned.clone();
        other.managed = false;
        match field {
            "server" => other.server.push_str("-other"),
            "provider" => other.provider = "fixture".into(),
            "pid" => other.pid -= 1,
            "start" => other.process_start.push('1'),
            "pane" => other.pane = "%999".into(),
            "session" => other.tmux_session = "$999".into(),
            "conversation" => other.session_id = "unrelated-thread".into(),
            _ => unreachable!(),
        }
        other.fill_metadata(&owned);
        assert!(!other.managed, "ownership crossed {field}");
    }
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut initial = owned.clone();
    initial.managed = false;
    append(dir.path(), "observed", &initial).unwrap();
    append(dir.path(), "observed", &owned).unwrap();
    let mut ended = owned.clone();
    ended.managed = false;
    ended.updated_ms += 1;
    ended.activity = Some(Activity::Stopped);
    append(dir.path(), "observed", &ended).unwrap();
    let restored = load(dir.path(), ended.updated_ms);
    assert!(!restored.is_empty());
    assert!(restored.iter().all(|entry| entry.managed));
    let mut serialized = serde_json::to_value(&owned).unwrap();
    serialized.as_object_mut().unwrap().remove("managed");
    assert!(!serde_json::from_value::<Entry>(serialized).unwrap().managed);
}

#[test]
fn idle_stop_checkpoint_survives_stale_activity_and_refuses_deleted_history() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut saved = entry();
    saved.updated_ms = 1;
    saved.session_file = "/tmp/exact-transcript.jsonl".into();
    saved.session_profile_id = Some("original-profile".into());
    save_before_idle_stop_at(dir.path(), &saved).unwrap();
    let rows = load(dir.path(), chrono::Utc::now().timestamp_millis());
    let checkpoint = rows
        .iter()
        .find(|row| row.agent_key() == saved.agent_key())
        .unwrap();
    assert_eq!(checkpoint.session_id, saved.session_id);
    assert_eq!(checkpoint.session_file, saved.session_file);
    assert_eq!(checkpoint.session_profile_id, saved.session_profile_id);
    let mut exited = saved.clone();
    exited.exited = true;
    delete_from(dir.path(), &exited).unwrap();
    assert!(save_before_idle_stop_at(dir.path(), &saved).is_err());
    assert!(load(dir.path(), chrono::Utc::now().timestamp_millis()).is_empty());
}

fn transcript(dir: &Path, id: &str, title: &str) -> String {
    let path = dir.join(format!("{id}.jsonl"));
    fs::write(
        &path,
        format!(
            "{}\n{}\n",
            serde_json::json!({"type":"title","title":title}),
            serde_json::json!({"type":"session","id":id,"cwd":dir,"title":"Stale header title"}),
        ),
    )
    .unwrap();
    path.to_string_lossy().into_owned()
}

/// A pane where `old`'s conversation runs live again, in this process, as
/// `provider`'s agent under the terminal title `title`.
fn pane(dir: &Path, old: &Entry, provider: &str, title: &str) -> Pane {
    Pane {
        server: old.server.clone(),
        session: old.tmux_session.clone(),
        session_name: old.project.clone(),
        managed_project: None,
        attached: true,
        activity: 0,
        window: "@1".into(),
        window_index: 1,
        window_name: "agent".into(),
        window_active: true,
        id: old.pane.clone(),
        index: 0,
        active: true,
        pid: std::process::id(),
        command: "fixture".into(),
        title: title.into(),
        title_fixed: false,
        cwd: dir.to_string_lossy().into_owned(),
        dead: false,
        program: None,
        agents: vec![crate::agents::discovery::Agent {
            provider: provider.parse().unwrap(),
            title: "New conversation".into(),
            pid: std::process::id(),
            session_id: old.session_id.clone(),
            state: State::Input,
            question_pending: false,
            detail: "Ready".into(),
            updated_ms: old.updated_ms + 1,
            source: "extension".into(),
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
        }],
    }
}

#[test]
fn archive_titles_recover_exact_conversations_without_mutating_transcripts_or_journals() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut first = entry();
    first.provider = "fixture".into();
    first.session_id = "first".into();
    first.server = "/tmp/socket,1,1,old-boot".into();
    first.title = "π > Use the Xdealer Browser Session".into();
    first.session_file = transcript(
        dir.path(),
        "first",
        "Deploy Unattended Named Browser Profiles",
    );
    let mut second = first.clone();
    second.pid -= 1;
    second.session_id = "second".into();
    second.session_file = transcript(dir.path(), "second", "Use the Xdealer Browser Session");
    second.updated_ms += 1;
    append(dir.path(), "observed", &first).unwrap();
    append(dir.path(), "observed", &second).unwrap();
    let contents = fs::read(&first.session_file).unwrap();
    let records = load(dir.path(), second.updated_ms);
    let entries = refresh_from(dir.path(), &[], &[], 10, second.updated_ms);
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.session_id.as_str(), entry.title.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("second", "Use the Xdealer Browser Session"),
            ("first", "Deploy Unattended Named Browser Profiles")
        ]
    );
    assert!(entries.iter().all(|entry| entry.exited));
    assert_eq!(fs::read(&first.session_file).unwrap(), contents);
    assert_eq!(
        serde_json::to_value(load(dir.path(), second.updated_ms)).unwrap(),
        serde_json::to_value(records).unwrap()
    );
}

#[test]
fn shared_file_never_merges_distinct_ids_but_reboot_incarnations_deduplicate() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut first = entry();
    first.provider = "fixture".into();
    first.session_id = "first".into();
    first.server = "/tmp/socket,1,1,old-boot".into();
    first.session_file = transcript(dir.path(), "first", "First title");
    let mut second = first.clone();
    second.pid -= 1;
    second.session_id = "second".into();
    second.updated_ms += 1;
    assert!(!first.same_conversation(&second));
    append(dir.path(), "hook", &first).unwrap();
    append(dir.path(), "hook", &second).unwrap();
    let mut resumed = first.clone();
    resumed.pid -= 2;
    resumed.server = "/tmp/socket,2,2,new-boot".into();
    resumed.updated_ms += 2;
    assert!(first.same_conversation(&resumed));
    append(dir.path(), "hook", &resumed).unwrap();
    let entries = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
    assert_eq!(
        entries.iter().map(|entry| entry.pid).collect::<Vec<_>>(),
        vec![resumed.pid, second.pid]
    );
    assert_eq!(entries[0].title, "First title");
    assert_eq!(entries[1].title, second.title);
    delete_from(dir.path(), &entries[0]).unwrap();
    let remaining = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
    assert_eq!(
        remaining
            .iter()
            .map(|entry| entry.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["second"]
    );
}

#[test]
fn reused_live_pane_does_not_supply_a_conversation_title() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut old = entry();
    old.provider = "fixture".into();
    old.session_file = transcript(dir.path(), &old.session_id, "Old conversation");
    old.title.clear();
    append(dir.path(), "hook", &old).unwrap();
    let pane = pane(dir.path(), &old, "fixture", "π > New conversation");
    assert!(
        live_entries(std::slice::from_ref(&pane), &[])[0]
            .title
            .is_empty()
    );
    // One with no transcript to read it from later keeps the title it shows.
    let mut stored = pane.clone();
    stored.agents[0].provider = vendetta_layers_testing::STORED.parse().unwrap();
    assert_eq!(live_entries(&[stored], &[])[0].title, "New conversation");
    // A harness that titles its pane is named by it.
    let mut titled = pane.clone();
    titled.agents[0].provider = vendetta_layers_testing::BRIDGED.parse().unwrap();
    titled.agents[0].title = "Generic agent label".into();
    titled.title = "Observed native title".into();
    assert_eq!(
        live_entries(&[titled], &[])[0].title,
        "Observed native title"
    );
    let entries = refresh_from(dir.path(), &[pane], &[], 10, old.updated_ms + 1);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "Old conversation");
    assert!(!entries[0].exited);
    let observed = load(dir.path(), old.updated_ms + 1);
    assert!(
        observed
            .iter()
            .all(|entry| entry.title != "New conversation")
    );
    let mut wrong = old.clone();
    wrong.session_id = "different".into();
    wrong.title = "Previously saved".into();
    wrong.recover_title();
    assert_eq!(wrong.title, "Previously saved");
    wrong.session_file = dir
        .path()
        .join("missing.jsonl")
        .to_string_lossy()
        .into_owned();
    wrong.recover_title();
    assert_eq!(wrong.title, "Previously saved");
}

/// A live agent whose harness titles its pane is named by the pane in
/// history as in the live list, and its harness is not asked for a title.
/// One whose pane has none yet, or that has exited, takes its transcript's.
#[test]
fn a_live_panes_title_comes_before_its_transcripts() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut old = entry();
    old.provider = vendetta_layers_testing::TITLED.into();
    old.session_file = transcript(dir.path(), &old.session_id, "Saved title");
    old.title.clear();
    append(dir.path(), "hook", &old).unwrap();
    let now = old.updated_ms + 1;
    let listed = |title: &str| {
        let pane = pane(dir.path(), &old, &old.provider, title);
        let mut entries = refresh_from(dir.path(), &[pane], &[], 10, now);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].exited);
        assert_eq!(entries[0].session_file, old.session_file);
        entries.remove(0).title
    };
    let asked = || vendetta_layers_testing::TITLES_ASKED.lock().unwrap().len();
    // Listed again, the transcript is remembered.
    for _ in 0..2 {
        assert_eq!(listed("Pane's title"), "Pane's title");
    }
    let observed = load(dir.path(), now);
    assert!(observed.iter().any(|entry| entry.title == "Pane's title"));
    assert!(observed.iter().all(|entry| entry.title != "Saved title"));
    assert_eq!(asked(), 0, "a title that is not used");
    // What was remembered without its title stands for no title.
    assert_eq!(
        listed(crate::agents::titles::host_name()),
        "Saved title",
        "a pane its agent has not titled"
    );
    assert_eq!(asked(), 1);
    assert_eq!(listed("Pane's title"), "Pane's title");
    let ended = vendetta_layers_testing::tempdir().unwrap();
    old.title = "Pane's title".into();
    append(ended.path(), "observed", &old).unwrap();
    let exited = refresh_from(ended.path(), &[], &[], 10, now);
    assert_eq!(exited.len(), 1);
    assert!(exited[0].exited);
    assert_eq!(exited[0].title, "Saved title");
}

#[test]
fn expiry_preserves_live_recent_and_locked_journals() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let old =
        std::time::SystemTime::now() - std::time::Duration::from_millis(MAX_AGE_MS as u64 + 60_000);
    let write = |name: &str, aged: bool| {
        let path = dir.path().join(name);
        fs::write(&path, b"[]").unwrap();
        if aged {
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        path
    };
    let expired = write("hook-codex-4294967295-1.json", true);
    let expired_lock = write("hook-codex-4294967295-1.lock", true);
    let recent = write("hook-codex-4294967295-2.json", false);
    let recent_lock = write("hook-codex-4294967295-2.lock", true);
    let held = write("hook-codex-4294967295-3.json", true);
    let held_lock = write("hook-codex-4294967295-3.lock", true);
    let lock = fs::OpenOptions::new().write(true).open(&held_lock).unwrap();
    lock.try_lock().unwrap();
    let lock = Lock(lock);
    let pid = std::process::id();
    let live = write(
        &format!(
            "hook-codex-{pid}-{}.json",
            crate::agents::discovery::process_start(pid)
        ),
        true,
    );
    let unknown = write("unrelated.json", true);
    load(dir.path(), chrono::Utc::now().timestamp_millis());
    assert!(!expired.exists());
    assert!(!expired_lock.exists());
    for path in [&recent, &recent_lock, &held, &held_lock, &live, &unknown] {
        assert!(path.exists(), "removed {}", path.display());
    }
    drop(lock);
    load(dir.path(), chrono::Utc::now().timestamp_millis());
    assert!(!held.exists());
    assert!(!held_lock.exists());
}

fn entry() -> Entry {
    Entry {
        server: vendetta_tmux::server_identity(&format!("/tmp/socket,{}", std::process::id())),
        boot: boot_id().into(),
        managed: false,
        pane: "%4".into(),
        tmux_session: "$1".into(),
        provider: "codex".into(),
        pid: u32::MAX,
        process_start: "99".into(),
        session_id: "thread".into(),
        session_profile_id: None,
        cwd: String::new(),
        session_file: String::new(),
        exited: false,
        state: State::Running,
        activity: None,
        detail: "Working".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        title: "Task".into(),
        project: "project".into(),
        tab: "1: agent".into(),
        background: Vec::new(),
        turn: None,
    }
}

#[test]
fn a_recovered_title_is_read_again_once_its_transcript_changes() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let transcript = dir.path().join("2026-11-04_recovered-1.jsonl");
    let write = |title: &str| {
        fs::write(
            &transcript,
            format!(
                "{}\n",
                serde_json::json!({"type":"session","id":"recovered-1",
                        "cwd":dir.path(),"title":title})
            ),
        )
        .unwrap();
    };
    let mut entry = entry();
    entry.provider = "fixture".into();
    entry.session_id = "recovered-1".into();
    entry.session_file = transcript.to_string_lossy().into_owned();
    let recovered = |entry: &Entry| {
        let mut entry = entry.clone();
        assert!(entry.recover_title());
        entry.title
    };
    write("First");
    assert_eq!(recovered(&entry), "First");
    assert_eq!(recovered(&entry), "First");
    write("Second name");
    assert_eq!(recovered(&entry), "Second name");
}

/// agy names a conversation only once it records one: its process that
/// exited unnamed had none, and history lists nothing to resume for it.
#[test]
fn an_exited_process_that_never_recorded_a_conversation_is_none() {
    vendetta_layers_testing::serve();
    let mut unnamed = entry();
    unnamed.provider = vendetta_layers_testing::RECORDED.into();
    unnamed.session_id = String::new();
    assert!(!unnamed.recover_title());
    let mut named = unnamed.clone();
    named.session_id = "8450c25d-669c-4a04-9749-d85544c1b90c".into();
    assert!(named.recover_title());
    // Another harness's unnamed process stays, under its process key.
    let mut other = unnamed.clone();
    other.provider = vendetta_layers_testing::STRICT.into();
    assert!(other.recover_title());
}

#[test]
fn a_conversation_no_record_or_file_holds_was_never_saved() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let strict = vendetta_layers_testing::STRICT;
    let id = "0f6c2a9e-5b1d-4c7e-9a43-2d8e6b1f7c05";
    let mut observed = entry();
    observed.provider = strict.into();
    observed.session_id = id.into();
    observed.session_file = String::new();
    append(dir.path(), "observed", &observed).unwrap();
    // The harness's folder, and the one a running agent's environment names.
    let own = vendetta_protocol_rt::dirs::of_test_process("home").join(".fixture/sessions");
    fs::create_dir_all(&own).unwrap();
    let mut agent = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "agents::discovery::tests::idle_until_killed",
            "--ignored",
        ])
        .env("VENDETTA_TEST_IDLE", "1")
        .env("FIXTURE_AGENT_DIR", dir.path().join("agent"))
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
    let never = || never_saved_in(dir.path(), strict, id, pid);
    assert!(!never(), "a folder that can't be read proves nothing");
    let sessions = dir.path().join("agent/sessions/project");
    fs::create_dir_all(&sessions).unwrap();
    assert!(never());
    // A transcript no header check would take, as one only just begun, in
    // either folder.
    for folder in [&sessions, &own] {
        let saved = folder.join(format!("1_{id}.jsonl"));
        fs::write(&saved, "{").unwrap();
        assert!(!never(), "{saved:?}");
        fs::remove_file(saved).unwrap();
    }
    assert!(never());
    // Only a harness whose transcript a resume needs proves it.
    assert!(!never_saved_in(dir.path(), "fixture", id, pid));
    assert!(!never_saved_in(dir.path(), strict, "", pid));
    // A link to nowhere may hide it.
    let link = sessions.join("moved");
    std::os::unix::fs::symlink(dir.path().join("away"), &link).unwrap();
    assert!(!never());
    fs::remove_file(link).unwrap();
    observed.session_file = "/transcripts/said.jsonl".into();
    observed.updated_ms += 1;
    append(dir.path(), "observed", &observed).unwrap();
    assert!(!never());
    let _ = agent.kill();
    let _ = agent.wait();
}

#[test]
fn a_transcript_hint_comes_from_the_journal_named_for_its_process() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut observed = entry();
    observed.provider = "fixture".into();
    observed.session_file = "/transcripts/observed.jsonl".into();
    append(dir.path(), "observed", &observed).unwrap();
    assert_eq!(
        session_file_from(
            dir.path(),
            &observed.boot,
            "fixture",
            observed.pid,
            &observed.process_start,
            &observed.session_id,
            observed.updated_ms
        ),
        Some(PathBuf::from("/transcripts/observed.jsonl"))
    );
}

#[test]
fn each_process_finds_its_own_journal_while_another_listing_is_reused() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let observed = |pid: u32| {
        let mut entry = entry();
        entry.provider = "fixture".into();
        entry.pid = pid;
        entry.session_file = format!("/transcripts/{pid}.jsonl");
        append(dir.path(), "observed", &entry).unwrap();
        entry
    };
    let first = observed(100);
    let second = observed(200);
    // The second's journal is older than the newest journals a listing reads,
    // so only the journal named for it can say where its transcript is.
    let old = SystemTime::now() - Duration::from_secs(3600);
    for name in [
        "observed-fixture-200-99.json",
        "observed-fixture-200-99.lock",
    ] {
        let path = dir.path().join(name);
        if path.exists() {
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
    for pid in 1000..1000 + LISTED_JOURNALS as u32 {
        observed(pid);
    }
    // A listing is reused only while its folder has been quiet a moment.
    fs::File::open(dir.path())
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(1))
        .unwrap();
    let hint = |entry: &Entry| {
        session_file_from(
            dir.path(),
            &entry.boot,
            "fixture",
            entry.pid,
            &entry.process_start,
            &entry.session_id,
            entry.updated_ms,
        )
    };
    assert_eq!(hint(&first), Some(PathBuf::from("/transcripts/100.jsonl")));
    assert_eq!(hint(&second), Some(PathBuf::from("/transcripts/200.jsonl")));
}

#[test]
fn transcript_hint_requires_exact_observed_process_and_session() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut exact = entry();
    exact.provider = "fixture".into();
    exact.session_file = dir
        .path()
        .join("custom literal transcript.jsonl")
        .to_string_lossy()
        .into_owned();
    let mut events = vec![exact.clone()];
    for index in 0..5 {
        let mut wrong = exact.clone();
        wrong.updated_ms += index + 1;
        wrong.session_file = dir
            .path()
            .join(format!("wrong-{index}.jsonl"))
            .to_string_lossy()
            .into_owned();
        match index {
            0 => wrong.boot = "other-boot".into(),
            1 => wrong.provider = "codex".into(),
            2 => wrong.pid -= 1,
            3 => wrong.process_start = "100".into(),
            _ => wrong.session_id = "other-thread".into(),
        }
        events.push(wrong);
    }
    fs::write(
        dir.path().join("custom.json"),
        serde_json::to_vec(&events).unwrap(),
    )
    .unwrap();
    assert_eq!(
        session_file_from(
            dir.path(),
            &exact.boot,
            "fixture",
            exact.pid,
            &exact.process_start,
            &exact.session_id,
            exact.updated_ms
        ),
        Some(PathBuf::from(&exact.session_file))
    );
    assert_eq!(
        session_file_from(
            dir.path(),
            &exact.boot,
            "fixture",
            exact.pid,
            "",
            &exact.session_id,
            exact.updated_ms
        ),
        None
    );
    assert_eq!(
        session_file_from(
            dir.path(),
            &exact.boot,
            "fixture",
            exact.pid,
            &exact.process_start,
            "",
            exact.updated_ms
        ),
        None
    );
}
#[test]
fn explicit_activity_overrides_legacy_text_and_preserves_repeated_attention() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut event = entry();
    event.state = State::Input;
    event.detail = "Turn complete · ready for you".into();
    let mut legacy = serde_json::to_value(&event).unwrap();
    legacy.as_object_mut().unwrap().remove("activity");
    let legacy: Entry = serde_json::from_value(legacy).unwrap();
    assert_eq!(legacy.activity, None);
    assert_eq!(legacy.activity(), Activity::Completed);

    for activity in [
        Activity::Input,
        Activity::Approval,
        Activity::Completed,
        Activity::Error,
        Activity::Working,
        Activity::Error,
    ] {
        event.activity = Some(activity);
        event.updated_ms += 1;
        assert_eq!(event.activity(), activity);
        assert!(append(dir.path(), "hook", &event).unwrap());
        assert!(!append(dir.path(), "hook", &event).unwrap());
    }
    let loaded = load(dir.path(), event.updated_ms);
    assert_eq!(
        loaded
            .iter()
            .map(|entry| entry.activity)
            .collect::<Vec<_>>(),
        vec![
            Some(Activity::Error),
            Some(Activity::Working),
            Some(Activity::Error),
            Some(Activity::Completed),
            Some(Activity::Approval),
            Some(Activity::Input),
        ]
    );
}
#[test]
fn journals_persist_transitions_without_tool_spam_and_separate_servers() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut e = entry();
    assert!(append(dir.path(), "hook", &e).unwrap());
    e.detail = "Tool: exec_command".into();
    assert!(!append(dir.path(), "hook", &e).unwrap());
    e.state = State::Input;
    e.detail = "Question needs an answer".into();
    e.updated_ms += 1;
    assert!(append(dir.path(), "hook", &e).unwrap());
    e.detail = "Turn complete · ready for you".into();
    e.updated_ms += 1;
    assert!(append(dir.path(), "hook", &e).unwrap());
    let loaded = load(dir.path(), e.updated_ms);
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded[0].activity(), Activity::Completed);
    assert_eq!(loaded[1].activity(), Activity::Input);
    assert!(load(dir.path(), e.updated_ms + MAX_AGE_MS + 1).is_empty());
}
#[test]
fn a_conversation_beyond_the_listed_journals_is_still_recorded() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let mut keys = Vec::new();
    for i in 0..=LISTED_JOURNALS {
        let mut e = entry();
        e.pid = 4_000_000 + i as u32;
        e.session_id = format!("thread-{i}");
        e.updated_ms = now - 1000;
        let path = dir.path().join(format!("observed-codex-{i}.json"));
        fs::write(&path, serde_json::to_vec(&vec![&e]).unwrap()).unwrap();
        // The first journal is the oldest file, as newer ones moved past it.
        let modified = old + std::time::Duration::from_secs(i as u64);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        keys.push(crate::agents::lifecycle::conversation(&e));
    }
    let listed = load(dir.path(), now);
    assert!(
        !listed
            .iter()
            .any(|entry| crate::agents::lifecycle::conversation(entry) == keys[0])
    );
    assert_eq!(recorded_in(dir.path(), &keys[0], now).len(), 1);
    assert_eq!(
        recorded_in(dir.path(), &keys[LISTED_JOURNALS], now).len(),
        1
    );
    assert!(recorded_in(dir.path(), "unknown", now).is_empty());
    // A listing leaves it out; a resume, asking by its key, finds it exited.
    assert!(
        !refresh_from(dir.path(), &[], &[], usize::MAX, now)
            .iter()
            .any(|entry| crate::agents::lifecycle::conversation(entry) == keys[0])
    );
    let resumable = conversation_from(dir.path(), &[], &[], &[keys[0].as_str()], now);
    assert_eq!(resumable.len(), 1);
    assert!(resumable[0].exited);
    assert_eq!(resumable[0].session_id, "thread-0");
    assert!(conversation_from(dir.path(), &[], &[], &["unknown"], now).is_empty());
    // Several in one read: each that resumes, none other.
    let several = conversation_from(
        dir.path(),
        &[],
        &[],
        &[keys[0].as_str(), keys[1].as_str(), "unknown"],
        now,
    );
    assert_eq!(
        several
            .iter()
            .map(|entry| entry.session_id.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        ["thread-0", "thread-1"].into()
    );
}

#[test]
fn a_conversation_older_than_the_week_stays_resumable_while_its_transcript_is_kept() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let transcript = dir.path().join("thread.jsonl");
    fs::write(&transcript, b"{}").unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let mut old = entry();
    old.state = State::Idle;
    old.updated_ms = now - MAX_AGE_MS - 6 * 24 * 60 * 60 * 1000;
    old.session_file = transcript.to_string_lossy().into_owned();
    old.cwd = dir.path().to_string_lossy().into_owned();
    let key = crate::agents::lifecycle::conversation(&old);
    let journal = dir.path().join("hook-codex-4294967295-99.json");
    fs::write(&journal, serde_json::to_vec(&vec![&old]).unwrap()).unwrap();
    let aged = std::time::SystemTime::now()
        - std::time::Duration::from_millis((now - old.updated_ms) as u64);
    fs::File::options()
        .write(true)
        .open(&journal)
        .unwrap()
        .set_modified(aged)
        .unwrap();
    // The history lists the week; its journal's expiry keeps the conversation.
    assert!(refresh_from(dir.path(), &[], &[], usize::MAX, now).is_empty());
    assert!(!journal.exists());
    let kept = dir.path().join("kept-codex-4294967295-99.json");
    assert!(kept.exists());
    assert!(
        fs::metadata(&kept)
            .unwrap()
            .modified()
            .unwrap()
            .elapsed()
            .unwrap()
            .as_millis()
            >= MAX_AGE_MS as u128
    );
    assert!(load(dir.path(), now).is_empty());
    // Asked by its key, as a resume asks, it is there, exited.
    let resumable = conversation_from(dir.path(), &[], &[], &[key.as_str()], now);
    assert_eq!(resumable.len(), 1);
    assert!(resumable[0].exited);
    assert_eq!(resumable[0].session_id, old.session_id);
    assert_eq!(recorded_in(dir.path(), &key, now).len(), 1);
    // A later expiry of the same process's other journal merges into it.
    let observed = dir.path().join("observed-codex-4294967295-99.json");
    fs::write(&observed, serde_json::to_vec(&vec![&old]).unwrap()).unwrap();
    fs::File::options()
        .write(true)
        .open(&observed)
        .unwrap()
        .set_modified(aged)
        .unwrap();
    load(dir.path(), now);
    assert!(!observed.exists());
    assert_eq!(read_journal(&kept).unwrap().len(), 1);
    // Once its transcript is gone nothing resumes it, and its record goes.
    fs::remove_file(&transcript).unwrap();
    assert!(conversation_from(dir.path(), &[], &[], &[key.as_str()], now).is_empty());
    assert!(!kept.exists());
    // Inside the week a record resumes without a transcript check, as the
    // history lists it.
    let mut recent = entry();
    recent.state = State::Idle;
    recent.updated_ms = now;
    recent.process_start = "98".into();
    recent.session_id = "recent".into();
    recent.session_file = transcript.to_string_lossy().into_owned();
    recent.cwd = dir.path().to_string_lossy().into_owned();
    let journal = dir.path().join("hook-codex-4294967295-98.json");
    fs::write(&journal, serde_json::to_vec(&vec![&recent]).unwrap()).unwrap();
    let key = crate::agents::lifecycle::conversation(&recent);
    let listed = conversation_from(dir.path(), &[], &[], &[key.as_str()], now);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].exited);
}

#[test]
fn a_conversation_its_process_left_is_still_recorded() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("recorded");
    instance.set_var("XDG_STATE_HOME", dir.path());
    let _entered = instance.enter();
    let mut left = entry();
    // A process that still runs.
    left.pid = std::process::id();
    left.process_start = vendetta_protocol_rt::process::process_start(left.pid);
    let mut now = left.clone();
    // As after `/clear`: another conversation of the same process.
    now.session_id = "next".into();
    now.updated_ms += 1;
    fs::create_dir_all(directory()).unwrap();
    assert!(append(&directory(), "hook", &left).unwrap());
    assert!(append(&directory(), "hook", &now).unwrap());
    assert!(went_on(&left) && !went_on(&now));
    let record = left.clone();
    let (left, now) = (left.conversation(), now.conversation());
    let before = unread();
    let listed = |keys: &[&str]| -> Vec<(String, bool)> {
        refresh_conversations(&[], &[], keys)
            .iter()
            .map(|entry| (entry.conversation(), entry.exited))
            .collect()
    };
    // Whoever asks for it by its key can resume it, beside the process.
    let both = [(now.clone(), false), (left.clone(), true)];
    assert_eq!(listed(&[&left, &now]), both);
    assert_eq!(listed(&[&left]), [(left.clone(), true)]);
    assert_eq!(recorded_of(&[&left, "unknown"]), [left.as_str()]);
    assert_eq!(unread(), before);
    let week = refresh(&[], &[], 10);
    assert!(week.iter().all(|entry| entry.conversation() != left));
    // Deleted, it stays gone, though the process's record of it is read again.
    let mut ended = entry();
    ended.exited = true;
    let receipts = lifecycle::directory();
    let made = lifecycle::prepare(&receipts, &[(ended, Vec::new())]).unwrap();
    assert!(lifecycle::recover_prepared(&receipts, &made[0]).unwrap());
    fs::write(
        directory().join("hook-again.json"),
        serde_json::to_vec(&[record]).unwrap(),
    )
    .unwrap();
    assert_eq!(recorded_of(&[&left]), [left.as_str()]);
    assert_eq!(listed(&[&left, &now]), [(now.clone(), false)]);
}

#[test]
fn a_conversation_its_process_left_is_deleted_alone() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("deleted-alone");
    instance.set_var("XDG_STATE_HOME", dir.path());
    let _entered = instance.enter();
    fs::create_dir_all(directory()).unwrap();
    // The process ended, in the conversation it went on to.
    let left = entry();
    let mut next = left.clone();
    next.session_id = "next".into();
    next.updated_ms += 1;
    assert!(append(&directory(), "hook", &left).unwrap());
    assert!(append(&directory(), "hook", &next).unwrap());
    let (key, next) = (left.conversation(), next.conversation());
    let mut left = apart(left);
    left.exited = true;
    let receipts = lifecycle::directory();
    let made = lifecycle::prepare(&receipts, &[(left, Vec::new())]).unwrap();
    assert!(lifecycle::recover_prepared(&receipts, &made[0]).unwrap());
    assert_eq!(deleted_for_good(&[&key, &next]).unwrap(), [key.as_str()]);
    let listed = refresh_conversations(&[], &[], &[&key, &next]);
    let listed: Vec<_> = listed.iter().map(Entry::conversation).collect();
    assert_eq!(listed, [next]);
}

/// Its chat names the process, which ended in the conversation it went on to. A journal
/// that never saw that one tells no more of the process than the other.
#[test]
fn a_conversation_an_ended_process_left_is_deleted_alone_by_that_process() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut left = entry();
    left.exited = true;
    let mut next = left.clone();
    next.session_id = "next".into();
    next.updated_ms += 1;
    assert!(append(dir.path(), "observed", &left).unwrap());
    assert!(append(dir.path(), "hook", &left).unwrap());
    assert!(append(dir.path(), "hook", &next).unwrap());
    let mut bound = left.clone();
    // As `lifecycle::exited_entry` has it.
    bound.updated_ms = 0;
    bound.session_file.clear();
    // Carried out twice, as by the deletion and by what recovers it.
    for _ in 0..2 {
        delete_from(dir.path(), &bound).unwrap();
        let kept = load_newest(dir.path(), next.updated_ms, usize::MAX, Window::Any);
        let kept: Vec<_> = kept.iter().map(Entry::conversation).collect();
        assert_eq!(kept, [next.conversation()]);
    }
    let deleted = |entry: &Entry| {
        conversation_deleted_in(dir.path(), &entry.provider, &entry.session_id).unwrap()
    };
    assert!(deleted(&left) && !deleted(&next));
}

#[test]
fn a_process_is_a_conversation_only_until_it_names_one() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("early");
    instance.set_var("XDG_STATE_HOME", dir.path());
    let _entered = instance.enter();
    fs::create_dir_all(directory()).unwrap();
    let mut early = entry();
    early.session_id.clear();
    early.session_file.clear();
    let mut named = entry();
    named.updated_ms += 1;
    let (process, conversation) = (early.process(), named.conversation());
    assert!(!is_recorded(&process));
    assert!(append(&directory(), "early", &early).unwrap());
    assert!(is_recorded(&process), "one that never named any");
    assert!(append(&directory(), "hook", &named).unwrap());
    assert!(!is_recorded(&process) && is_recorded(&conversation));
}

#[test]
fn journals_bound_retention_and_ignore_damaged_files() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut e = entry();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    for i in 0..300 {
        e.state = if i % 2 == 0 {
            State::Running
        } else {
            State::Input
        };
        e.updated_ms += 1;
        // append is best-effort under contention, including another test's
        // fork briefly inheriting its lock. This fixture tests retention,
        // not that every nonblocking write acquires its lock immediately.
        while !append(dir.path(), "hook", &e).unwrap() {
            assert!(
                std::time::Instant::now() < deadline,
                "Fixture journal stayed blocked"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    let before = unread();
    load(dir.path(), e.updated_ms);
    assert_eq!(unread(), before, "every journal was read");
    fs::write(dir.path().join("broken.json"), b"{partial").unwrap();
    let loaded = load(dir.path(), e.updated_ms);
    assert!(unread() > before, "one could not be, and that is told");
    assert_eq!(loaded.len(), JOURNAL_LIMIT);
    assert_eq!(loaded[0].updated_ms, e.updated_ms);
}

#[test]
fn restart_and_reboot_archives_keep_identity_despite_reused_process_ticks() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let current = entry();
    let mut archived = current.clone();
    archived.pid = std::process::id();
    archived.process_start = crate::agents::discovery::process_start(archived.pid);
    let (prefix, _) = archived.server.rsplit_once(',').unwrap();
    archived.server = format!("{prefix},previous-boot");
    archived.boot = "previous-boot".into();
    append(dir.path(), "hook", &archived).unwrap();
    let entries = refresh_from(dir.path(), &[], &[], 10, archived.updated_ms);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].exited);
    assert!(entries[0].process_exited());
    assert_eq!(entries[0].server, archived.server);
    assert_eq!(entries[0].project, archived.project);
    assert_eq!(entries[0].tab, archived.tab);
    delete_from(dir.path(), &entries[0]).unwrap();
    assert!(refresh_from(dir.path(), &[], &[], 10, archived.updated_ms).is_empty());

    let mut legacy = current.clone();
    legacy.pid = std::process::id();
    legacy.process_start = crate::agents::discovery::process_start(legacy.pid);
    legacy.server = legacy.server.rsplit_once(',').unwrap().0.to_owned();
    legacy.boot = "legacy-boot".into();
    assert!(append(dir.path(), "observed", &legacy).unwrap());
    let entries = refresh_from(dir.path(), &[], &[], 10, legacy.updated_ms);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].exited && entries[0].process_exited());
    assert_eq!(entries[0].server, legacy.server);
}

#[test]
fn namespace_comparison_preserves_commas_and_ignores_only_lifetime_fields() {
    assert!(same_server("/tmp/sock,123,4", "/tmp/sock,456,9,new-boot"));
    assert!(same_server("/tmp/sock", "/tmp/sock,456,9,new-boot"));
    assert!(same_server("/tmp/sock,123,4", "/tmp/sock"));
    assert!(same_server(
        "/tmp/sock,with",
        "/tmp/sock,with,456,9,new-boot"
    ));
    assert!(!same_server("/tmp/sock", "/tmp/sock-other,456,9,new-boot"));
    assert!(!same_server("", "/tmp/sock,456,9,new-boot"));
    assert!(same_server(
        "/tmp/sock,with,123,4",
        "/tmp/sock,with,456,9,new-boot"
    ));
    assert!(!same_server("/tmp/sock,123,4", "/tmp/sock-other,123,4"));
    assert!(!same_server("/tmp/sock,123,4", "/tmp/sock,with,123,4"));
    assert!(!same_server("", ""));
}

#[test]
fn restored_live_conversation_replaces_legacy_archive_and_keeps_resume_file() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let current = entry();
    let mut archived = current.clone();
    archived.boot = "retired-boot".into();
    archived.server = "/tmp/retired-server,123,99".into();
    archived.provider = "fixture".into();
    archived.pid = std::process::id();
    archived.process_start = crate::agents::discovery::process_start(archived.pid);
    archived.session_file = dir
        .path()
        .join("exact.jsonl")
        .to_string_lossy()
        .into_owned();
    append(dir.path(), "hook", &archived).unwrap();
    let pane = Pane {
        server: current.server.clone(),
        session: "$7".into(),
        session_name: "restored project".into(),
        managed_project: Some("restored project".into()),
        attached: true,
        activity: 0,
        window: "@8".into(),
        window_index: 1,
        window_name: "restored tab".into(),
        window_active: true,
        id: "%9".into(),
        index: 0,
        active: true,
        pid: archived.pid,
        command: "fixture".into(),
        title: "Restored conversation".into(),
        title_fixed: false,
        cwd: dir.path().to_string_lossy().into_owned(),
        dead: false,
        program: None,
        agents: vec![crate::agents::discovery::Agent {
            provider: archived.provider.parse().unwrap(),
            title: "Restored conversation".into(),
            pid: archived.pid,
            session_id: archived.session_id.clone(),
            state: State::Input,
            question_pending: false,
            detail: "Ready for a prompt".into(),
            updated_ms: archived.updated_ms + 1,
            source: "extension".into(),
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
        }],
    };
    let observed = live_entries(std::slice::from_ref(&pane), &[]);
    assert!(observed[0].matches_pane(&pane));
    let mut colliding = pane.clone();
    colliding.server = archived.server.clone();
    assert!(!observed[0].matches_pane(&colliding));
    let entries = refresh_from(dir.path(), &[pane], &[], 10, archived.updated_ms + 1);
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].exited);
    assert_eq!(entries[0].server, current.server);
    assert_eq!(entries[0].pane, "%9");
    assert_eq!(entries[0].tmux_session, "$7");
    assert_eq!(entries[0].project, "restored project");
    assert_eq!(entries[0].session_file, archived.session_file);
}

#[test]
fn sparse_hook_metadata_survives_process_and_conversation_deduplication() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut original = entry();
    original.server = "/tmp/socket,123,99".into();
    original.cwd = dir.path().to_string_lossy().into_owned();
    original.session_file = dir
        .path()
        .join("conversation.jsonl")
        .to_string_lossy()
        .into_owned();
    append(dir.path(), "observed", &original).unwrap();
    let mut resumed = original.clone();
    resumed.server = entry().server;
    resumed.pid -= 1;
    resumed.process_start = "100".into();
    resumed.updated_ms += 1;
    resumed.cwd.clear();
    resumed.session_file.clear();
    resumed.title.clear();
    resumed.project.clear();
    resumed.tab.clear();
    resumed.state = State::Input;
    resumed.detail = "Turn complete · ready for you".into();
    append(dir.path(), "hook", &resumed).unwrap();
    // A linked pane observation must not create a second archived row.
    let mut linked = original.clone();
    linked.pane = "%8".into();
    linked.tmux_session = "$2".into();
    append(dir.path(), "hook", &linked).unwrap();
    for _ in 0..2 {
        let entries = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
        assert_eq!(entries.len(), 1);
        let archived = &entries[0];
        assert!(archived.exited);
        assert_eq!(archived.pid, resumed.pid);
        assert_eq!(archived.server, resumed.server);
        assert_eq!(archived.activity(), Activity::Completed);
        assert_eq!(archived.title, original.title);
        assert_eq!(archived.cwd, original.cwd);
        assert_eq!(archived.session_file, original.session_file);
        assert_eq!(archived.project, original.project);
        assert_eq!(archived.tab, original.tab);
    }
}

#[test]
fn live_filtered_processes_are_not_archived_but_reused_pids_are() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut current = entry();
    current.pid = std::process::id();
    current.process_start = crate::agents::discovery::process_start(current.pid);
    append(dir.path(), "hook", &current).unwrap();
    assert!(refresh_from(dir.path(), &[], &[], 10, current.updated_ms).is_empty());
    let mut previous = current.clone();
    previous.process_start = "0".into();
    previous.session_id = "previous-conversation".into();
    append(dir.path(), "observed", &previous).unwrap();
    let entries = refresh_from(dir.path(), &[], &[], 10, current.updated_ms);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].exited);
    assert_eq!(entries[0].session_id, previous.session_id);
    current.exited = true;
    assert!(delete_from(dir.path(), &current).is_err());
    assert!(!current.process_exited());
}

#[test]
fn deletion_tombstones_prevent_late_writers_and_older_process_resurrection() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let transcript = dir.path().join("conversation.jsonl");
    fs::write(&transcript, b"private conversation").unwrap();
    let mut previous = entry();
    previous.server = "/tmp/socket,123,99".into();
    previous.session_file = transcript.to_string_lossy().into_owned();
    append(dir.path(), "observed", &previous).unwrap();
    let mut latest = previous.clone();
    latest.server = entry().server;
    latest.pid -= 1;
    latest.process_start = "100".into();
    latest.updated_ms += 1;
    append(dir.path(), "hook", &latest).unwrap();
    let archived = refresh_from(dir.path(), &[], &[], 10, latest.updated_ms);
    delete_from(dir.path(), &archived[0]).unwrap();
    assert!(!append(dir.path(), "observed", &latest).unwrap());
    assert!(!append(dir.path(), "hook", &previous).unwrap());
    // A harness's extension can finish its atomic rename after Rust deletion.
    fs::write(
        dir.path().join("delayed.json"),
        serde_json::to_vec(&[latest.clone(), previous]).unwrap(),
    )
    .unwrap();
    assert!(refresh_from(dir.path(), &[], &[], 10, latest.updated_ms).is_empty());
    assert_eq!(fs::read(&transcript).unwrap(), b"private conversation");
    // A genuinely new process is not permanently banned from this conversation.
    latest.pid -= 1;
    latest.process_start = "101".into();
    latest.updated_ms += 1;
    assert!(append(dir.path(), "hook", &latest).unwrap());
    let entries = refresh_from(dir.path(), &[], &[], 10, latest.updated_ms);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].pid, latest.pid);
    // Past both the fixture's bumped times and the tombstone's own clock.
    let next_week = chrono::Utc::now().timestamp_millis().max(latest.updated_ms) + MAX_AGE_MS + 1;
    assert!(load(dir.path(), next_week).is_empty());
    assert!(deleted(dir.path()).unwrap().is_empty());
}

/// `/clear` starts another conversation in the same process: only the one picked counts as deleted.
#[test]
fn a_deletion_is_of_no_other_conversation_its_process_ran() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut last = entry();
    let mut journal = Vec::new();
    for session in ["cleared", "last"] {
        last.session_id = session.into();
        last.updated_ms += 1;
        journal.push(last.clone());
    }
    let journal = serde_json::to_vec(&journal).unwrap();
    fs::write(dir.path().join("one.json"), journal).unwrap();
    last.exited = true;
    delete_from(dir.path(), &last).unwrap();
    let deleted =
        |session: &str| conversation_deleted_in(dir.path(), &last.provider, session).unwrap();
    assert!(deleted("last") && !deleted("cleared"));
}

#[test]
fn a_conversation_started_again_is_told_by_its_process_and_its_first_record() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let key = |session: &str| {
        let mut entry = entry();
        entry.session_id = session.into();
        entry.conversation()
    };
    let since = |session: &str, at_ms| started_since_in(dir.path(), &key(session), at_ms).unwrap();
    let ran = |pid: u32, session: &str, at_ms: i64| {
        let mut entry = entry();
        (entry.pid, entry.session_id, entry.updated_ms) = (pid, session.into(), at_ms);
        entry.boot = "another boot".into();
        entry.detail = at_ms.to_string();
        append(dir.path(), "hook", &entry).unwrap();
    };
    let now = chrono::Utc::now().timestamp_millis();
    let (before, asked, after) = (now - 2000, now - 1000, now);
    assert!(!since("rests", asked));
    // At rest since before; what its process recorded later is no start.
    ran(1, "rests", before);
    ran(1, "rests", after);
    assert!(!since("rests", asked));
    // The same process goes back to another conversation: that began again.
    ran(2, "left", before);
    ran(3, "other", before);
    ran(3, "left", after);
    assert!(since("left", asked) && !since("other", asked));
    // An observation's time is of what was said last: its process says when it started.
    let mut own = entry();
    own.pid = std::process::id();
    own.process_start = vendetta_protocol_rt::process::process_start(own.pid);
    own.session_id = "own".into();
    let start = started_ms(&own.boot, &own.process_start).unwrap();
    own.updated_ms = start - 5000;
    append(dir.path(), "observed", &own).unwrap();
    assert!(since("own", start) && !since("own", start + 1));

    fs::write(dir.path().join("broken.json"), "{").unwrap();
    assert!(started_since_in(dir.path(), &key("rests"), asked).is_err());
}

/// A receipt stands for exactly its conversation, and only until another process
/// runs that: neither the end nor the loss of what recorded the run revives it.
#[test]
fn a_receipt_is_void_for_good_once_its_conversation_runs_again() {
    vendetta_layers_testing::serve();
    let (dir, receipts) = (directory(), lifecycle::directory());
    let transcript = vendetta_layers_testing::tempdir().unwrap();
    let transcript = transcript.path().join("gone.jsonl");
    let ran = |pid: u32, session: &str| {
        let mut entry = entry();
        (entry.pid, entry.session_id) = (pid, session.into());
        entry.session_file = transcript.to_string_lossy().into_owned();
        entry
    };
    let later = |pid: u32, session: &str| {
        let mut entry = ran(pid, session);
        entry.updated_ms += 1000;
        entry
    };
    let delete = |pid: u32, session: &str| {
        let mut entry = ran(pid, session);
        entry.exited = true;
        let made = lifecycle::prepare(&receipts, &[(entry, Vec::new())]).unwrap();
        assert!(lifecycle::recover_prepared(&receipts, &made[0]).unwrap());
    };
    let key = |session: &str| lifecycle::conversation(&ran(1, session));
    let deleted = |session: &str| !deleted_for_good(&[&key(session)]).unwrap().is_empty();
    let base = u32::MAX - 100;
    // One process, `/clear` between them: the second alone is deleted.
    append(&dir, "hook", &ran(base, "first")).unwrap();
    append(&dir, "hook", &ran(base, "second")).unwrap();
    delete(base, "second");
    assert!(deleted("second") && !deleted("first"));
    let both = [key("first"), key("second")];
    let both = both.each_ref().map(String::as_str);
    assert_eq!(deleted_for_good(&both).unwrap(), [key("second")]);
    // The process that was deleted voids nothing, late as its word may be.
    void_receipts(&dir, &later(base, "second"));
    assert!(deleted("second"));
    // Another runs it: what it wrote goes, and the receipt stays void.
    append(&dir, "hook", &later(base + 1, "second")).unwrap();
    assert!(!deleted("second"));
    let journal = |pid: u32| dir.join(format!("hook-codex-{pid}-99.json"));
    fs::remove_file(journal(base + 1)).unwrap();
    assert!(!deleted("second"));
    // Deleted once more, it is.
    delete(base + 1, "second");
    assert!(deleted("second"));
    // A run recorded without the mark leaves it when its record goes at last; a
    // record older than the receipt is no run after it, there or gone.
    let kept = dir.join("kept-codex-7-99.json");
    let hour = 60 * 60 * 1000;
    for (later, stands) in [(-hour, true), (hour, false)] {
        let mut record = ran(7, "second");
        record.updated_ms = chrono::Utc::now().timestamp_millis() + later;
        fs::write(&kept, serde_json::to_vec(&[record]).unwrap()).unwrap();
        assert_eq!(deleted("second"), stands);
        assert_eq!(conversation_deleted("codex", "second").unwrap(), stands);
        prune_kept(&kept);
        assert!(!kept.exists());
        assert_eq!(deleted("second"), stands);
    }
    // A worker's start marks what a later record shows, and nothing by an older one.
    delete(10, "second");
    for (later, stands) in [(-hour, true), (hour, false)] {
        let mut record = ran(7, "second");
        record.updated_ms = chrono::Utc::now().timestamp_millis() + later;
        fs::write(&kept, serde_json::to_vec(&[record]).unwrap()).unwrap();
        void_earlier_receipts().unwrap();
        fs::remove_file(&kept).unwrap();
        assert_eq!(deleted("second"), stands);
    }
    // What can't be read proves nothing.
    delete(8, "third");
    assert!(deleted("third"));
    // A sandbox's or another worker's is theirs to say: nothing here marks it.
    let own = key("third");
    let wrapped = [
        vendetta_protocol::sandbox_key("box", &own).unwrap(),
        vendetta_protocol::worker_key("00112233aabbccdd", &own).unwrap(),
    ];
    assert!(
        deleted_for_good(&wrapped.each_ref().map(String::as_str))
            .unwrap()
            .is_empty()
    );
    fs::write(journal(9), "{").unwrap();
    assert!(deleted_for_good(&[&key("third")]).is_err());
}

/// A process that left the conversation by `/clear` before its deletion, and still
/// runs, has a record of it: no later run, until it goes back to the conversation.
#[test]
fn a_running_process_that_left_a_deleted_conversation_did_not_run_it_again() {
    vendetta_layers_testing::serve();
    let (dir, receipts) = (directory(), lifecycle::directory());
    let pid = std::process::id();
    let at = chrono::Utc::now().timestamp_millis();
    let start = crate::agents::discovery::process_start(pid);
    let ran = |running: bool, session: &str| {
        let mut entry = entry();
        entry.session_id = session.into();
        if running {
            entry.boot = boot_id().into();
            (entry.pid, entry.process_start) = (pid, start.clone());
        }
        entry
    };
    let key = lifecycle::conversation(&ran(true, "left"));
    let gone = || !deleted_for_good(&[&key]).unwrap().is_empty();
    append(&dir, "hook", &ran(false, "left")).unwrap();
    for session in ["left", "other"] {
        append(&dir, "hook", &ran(true, session)).unwrap();
    }
    assert!(!ran(true, "left").process_exited() && !gone());
    // What the running one's hooks last said of each, which a worker reads again
    // at its start.
    let state = crate::agents::hooks::directory();
    let status = |session: &str| -> HookRecord {
        serde_json::from_value(serde_json::json!({
            "provider": "codex", "pid": pid, "process_start": start, "session_id": session,
            "state": "idle", "detail": "", "updated_ms": at,
            "cwd": "", "heartbeat_ms": 0,
        }))
        .unwrap()
    };
    let old = status("left");
    old.write(&state).unwrap();
    status("other").write(&state).unwrap();
    let mut ended = ran(false, "left");
    ended.exited = true;
    let made = lifecycle::prepare(&receipts, &[(ended, Vec::new())]).unwrap();
    assert!(lifecycle::recover_prepared(&receipts, &made[0]).unwrap());
    let sessions = || {
        let entries = load_newest(&dir, 0, usize::MAX, Window::Any).into_iter();
        entries.map(|entry| entry.session_id).collect::<Vec<_>>()
    };
    assert_eq!(sessions(), ["other"], "the running one stays recorded");
    assert!(gone());
    append(&dir, "hook", &ran(true, "other")).unwrap();
    assert!(gone());
    assert!(!old.file(&state).exists() && status("other").file(&state).exists());
    // Read again all the same, it is no later run.
    assert!(!hook_journaled(&old));
    record_hook(&old).unwrap();
    assert!(gone() && conversation_deleted("codex", "left").unwrap());
    // It went back just before a deletion, which its journal does not have yet.
    let mut back = status("left");
    back.updated_ms += 1000;
    back.write(&state).unwrap();
    crate::agents::hooks::forget(&state, &ran(true, "left"));
    assert!(back.file(&state).exists());
    // It goes back: used from here on, also once its journal dropped the record.
    let mut back = ran(true, "left");
    back.updated_ms += 1000;
    append(&dir, "hook", &back).unwrap();
    assert!(!gone() && !conversation_deleted("codex", "left").unwrap());
    assert!(!gone());
    for file in fs::read_dir(&dir).unwrap().flatten() {
        if file.file_name() != "deleted.json" {
            fs::remove_file(file.path()).unwrap();
        }
    }
    assert!(!gone() && !conversation_deleted("codex", "left").unwrap());
}

#[test]
fn deleted_conversations_are_known_by_provider_and_session() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let exited = entry();
    assert!(!exited.session_id.is_empty());
    append(dir.path(), "hook", &exited).unwrap();
    let deleted = |provider: &str, session: &str| {
        conversation_deleted_in(dir.path(), provider, session).unwrap()
    };
    assert!(!deleted(&exited.provider, &exited.session_id));
    let archived = refresh_from(dir.path(), &[], &[], 10, exited.updated_ms);
    delete_from(dir.path(), &archived[0]).unwrap();
    assert!(deleted(&exited.provider, &exited.session_id));
    // A week later the deletion is still on disk, and forgotten.
    let path = dir.path().join("deleted.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let long_ago = chrono::Utc::now().timestamp_millis() - MAX_AGE_MS - 1;
    saved[0]["deleted_ms"] = long_ago.into();
    fs::write(&path, saved.to_string()).unwrap();
    assert!(!deleted(&exited.provider, &exited.session_id));
    assert!(!deleted("other-provider", &exited.session_id));
    assert!(!deleted(&exited.provider, "another-session"));
    assert!(!deleted(&exited.provider, ""));
}

#[test]
fn a_conversations_transcript_comes_from_its_newest_entry() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut older = entry();
    older.session_file = "/old/thread.jsonl".into();
    append(dir.path(), "hook", &older).unwrap();
    let mut newer = older.clone();
    newer.pid -= 1;
    newer.updated_ms += 1;
    newer.session_file = "/new/thread.jsonl".into();
    append(dir.path(), "hook", &newer).unwrap();
    assert_eq!(
        session_file_in(dir.path(), &older.provider, &older.session_id).as_deref(),
        Some("/new/thread.jsonl")
    );
    assert_eq!(
        session_file_in(dir.path(), "fixture", &older.session_id),
        None
    );
    assert_eq!(session_file_in(dir.path(), &older.provider, ""), None);
}

#[test]
fn a_resumed_agent_seen_before_it_titles_its_pane_keeps_the_conversations_title() {
    use crate::agents::harness::sessions::tests::{CLAUDE_ID, claude_record};
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let transcript = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
    fs::write(&transcript, format!("{}\n", claude_record(dir.path()))).unwrap();
    let mut first = entry();
    first.provider = vendetta_layers_testing::BRIDGED.into();
    first.session_id = CLAUDE_ID.into();
    first.session_file = transcript.to_string_lossy().into_owned();
    first.title = "hello sandbox".into();
    append(dir.path(), "observed", &first).unwrap();
    // Resumed, then observed once while tmux still titled its pane with the
    // host's name, and closed before the agent set its own.
    let pane = Pane {
        server: first.server.clone(),
        session: first.tmux_session.clone(),
        session_name: first.project.clone(),
        managed_project: None,
        attached: true,
        activity: 0,
        window: "@1".into(),
        window_index: 1,
        window_name: "agent".into(),
        window_active: true,
        id: first.pane.clone(),
        index: 0,
        active: true,
        pid: std::process::id(),
        command: "bridged-agent".into(),
        title: crate::agents::titles::host_name().into(),
        title_fixed: false,
        cwd: dir.path().to_string_lossy().into_owned(),
        dead: false,
        program: None,
        agents: vec![crate::agents::discovery::Agent {
            provider: vendetta_layers_testing::BRIDGED.parse().unwrap(),
            title: String::new(),
            pid: std::process::id(),
            session_id: CLAUDE_ID.into(),
            state: State::Unknown,
            question_pending: false,
            detail: String::new(),
            updated_ms: first.updated_ms + 1,
            source: "hook".into(),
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
        }],
    };
    let mut resumed = live_entries(&[pane], &[]).remove(0);
    assert_eq!(resumed.title, "");
    resumed.pid = u32::MAX - 1;
    age_journals(dir.path());
    append(dir.path(), "observed", &resumed).unwrap();
    let entries = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(entries[0].exited);
    assert_eq!(entries[0].pid, u32::MAX - 1);
    assert_eq!(entries[0].title, "hello sandbox");
}

#[test]
fn a_restarted_worker_journals_no_hook_record_the_history_already_holds() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    // A pid no process has: no host to ask, no working directory to read.
    let record = |session: &str, state: State, activity: Activity, updated_ms: i64| HookRecord {
        shared: false,
        provider: "agy".into(),
        pid: u32::MAX - 1,
        process_start: "8".into(),
        session_id: session.into(),
        state,
        activity: Some(activity),
        question_pending: Some(false),
        detail: "Working".into(),
        updated_ms,
        heartbeat_ms: 0,
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        turn: None,
        unseen: None,
        question_call: None,
        model_moved: None,
        approval_ms: None,
        title: None,
    };
    let entries = || -> usize {
        let raw = fs::read(dir.join(format!("hook-agy-{}-8.json", u32::MAX - 1))).unwrap();
        serde_json::from_slice::<Vec<Entry>>(&raw).unwrap().len()
    };
    let first = record("one", State::Running, Activity::Working, 1);
    let second = record("two", State::Running, Activity::Working, 2);
    // What the worker journals as it first sees a record after starting.
    let journal_first = |record: &HookRecord| {
        if !hook_journaled_in(dir, record) {
            record_hook_in(dir, record).unwrap();
        }
    };
    journal_first(&first);
    journal_first(&second);
    assert_eq!(entries(), 2);
    // Restarted, it reads both again, the older conversation's not last.
    journal_first(&first);
    journal_first(&second);
    assert_eq!(entries(), 2);
    // A record whose activity moved on is journaled.
    let answered = record("one", State::Input, Activity::Completed, 3);
    assert!(!hook_journaled_in(dir, &answered));
    journal_first(&answered);
    assert_eq!(entries(), 3);
}

#[test]
fn an_exited_agents_hook_record_is_placed_where_its_hook_ran() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path().join("history");
    let project = directory.path().join("journal-project");
    fs::create_dir_all(project.join(".git")).unwrap();
    // A pid no process has: the agent exited before the worker read it.
    let record = HookRecord {
        shared: false,
        provider: "agy".into(),
        pid: u32::MAX - 2,
        process_start: "9".into(),
        session_id: "gone".into(),
        state: State::Idle,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "Done".into(),
        updated_ms: 1,
        heartbeat_ms: 0,
        cwd: project.to_string_lossy().into_owned(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        turn: Some("t1".into()),
        unseen: None,
        question_call: None,
        model_moved: None,
        approval_ms: None,
        title: None,
    };
    record_hook_in(&dir, &record).unwrap();
    let raw = fs::read(dir.join(format!("hook-agy-{}-9.json", u32::MAX - 2))).unwrap();
    let entries: Vec<Entry> = serde_json::from_slice(&raw).unwrap();
    assert_eq!(entries[0].cwd, project.to_string_lossy());
    assert_eq!(entries[0].project, "journal-project");
    assert_eq!(entries[0].activity(), Activity::Completed);
    assert_eq!(entries[0].turn.as_deref(), Some("t1"));
}

#[test]
fn a_process_proven_gone_stays_gone_and_a_running_one_is_never_remembered_gone() {
    let pid = std::process::id();
    let start = crate::agents::discovery::process_start(pid);
    assert!(!start.is_empty());
    assert!(!process_exited(pid, &start));
    // Another process that once had this pid.
    let earlier = format!("{}0", start);
    assert!(process_exited(pid, &earlier));
    assert!(process_exited(pid, &earlier));
    assert!(!process_exited(pid, &start));
}

/// macOS tells the start of no other user's process, and an ended agent's number may be one's now.
#[test]
fn a_process_whose_number_another_user_has_now_has_exited() {
    // The first process is root's, and this one is not it.
    let start = crate::agents::discovery::process_start(std::process::id());
    assert!(process_exited(1, &start));
    assert_eq!(
        another_users(1),
        cfg!(target_os = "macos") && vendetta_protocol_rt::process::uid() != 0
    );
    assert!(!another_users(std::process::id()));
}

#[test]
fn a_process_that_ended_unreaped_has_exited() {
    #[allow(clippy::disallowed_methods)]
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    let start = crate::agents::discovery::process_start(pid);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !vendetta_protocol_rt::process::zombie(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the child never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(process_exited(pid, &start));
    child.wait().unwrap();
}

/// Makes every journal in `dir` older than the next one written: two written
/// a moment apart can share one coarse file time.
fn age_journals(dir: &std::path::Path) {
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(then)
                .unwrap();
        }
    }
}

/// What the worker listed running is told from what its hooks alone reported, as a run an agent
/// started in a turn of its own.
#[test]
fn only_what_ran_among_the_workers_agents_was_observed() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut entry = entry();
    append(dir.path(), "hook", &entry).unwrap();
    entry.exited = true;
    assert!(!observed_in(dir.path(), &entry));
    observe(dir.path(), &entry);
    assert!(observed_in(dir.path(), &entry));
    // Looked for once: what was observed stays so, its journal there or not.
    let journal = dir.path().join(format!("{}.json", observation(&entry)));
    fs::remove_file(journal).unwrap();
    assert!(observed_in(dir.path(), &entry));
}
