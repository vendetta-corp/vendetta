//! Core events and per-tick reads across many chats.

use super::*;

fn call_names(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect()
}

#[test]
fn a_reply_reaches_its_chat_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        for n in 0..30 {
            let mut extra = agent("idle");
            extra["id"] = json!(format!("live-{n}"));
            extra["conversation_key"] = json!(format!("conversation-{n}"));
            extra["process_key"] = json!(format!("process-{n}"));
            extra["session_id"] = json!(format!("session-{n}"));
            extra["pane"] = json!(format!("%{}", n + 10));
            harness.agents.push(extra);
        }
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..20 {
        router.tick().unwrap();
    }
    let count = router.state.topics.len();
    assert!(count > 2 * TOPICS_PER_TICK, "{count} chats");
    // Other agents keep changing; their agents events must not bury a reply.
    for _ in 0..3 {
        inbox.push(vendetta_protocol::Event::Agents);
        router.tick().unwrap();
    }
    // The chat the rotation reaches last.
    let far = (router.next_topic + count - 1) % count;
    let key = router.state.topics[far].conversation_key.clone();
    let (process, id) = {
        let harness = harness.lock();
        let agent = harness
            .agents
            .iter()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        (
            agent["process_key"].as_str().unwrap().to_owned(),
            agent["id"].clone(),
        )
    };
    harness.lock().calls.clear();
    inbox.push(vendetta_protocol::Event::Transcript {
        process_key: process,
    });
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "read_agent_messages" && args["id"] == id),
        "the chat whose agent wrote was not read this tick"
    );
}

/// A router with 31 chats, ticked until each has been synced, and the
/// chat its rotation reaches last.
fn many_chats() -> (
    tempfile::TempDir,
    Arc<Mutex<Harness>>,
    Router,
    Arc<crate::inbox::Inbox>,
    usize,
) {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        for n in 0..30 {
            let mut extra = agent("idle");
            extra["id"] = json!(format!("live-{n}"));
            extra["conversation_key"] = json!(format!("conversation-{n}"));
            extra["process_key"] = json!(format!("process-{n}"));
            extra["session_id"] = json!(format!("session-{n}"));
            extra["pane"] = json!(format!("%{}", n + 10));
            harness.agents.push(extra);
        }
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..20 {
        router.tick().unwrap();
    }
    let count = router.state.topics.len();
    assert!(count > 2 * TOPICS_PER_TICK, "{count} chats");
    let far = (router.next_topic + count - 1) % count;
    (directory, harness, router, inbox, far)
}

#[test]
fn a_renamed_agent_s_chat_is_retitled_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    {
        let mut harness = harness.lock();
        let agent = harness
            .agents
            .iter_mut()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        agent["title"] = json!("Owner name");
    }
    // A prompt sent right after the rename resolves the agent anew.
    if let Some(handle) = router.handles.get_mut(&key) {
        handle.title = "Owner name".into();
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].name.ends_with("/ Owner name"),
        "{}",
        router.state.topics[far].name
    );
}

#[test]
fn a_renamed_exited_conversation_s_chat_is_retitled_at_the_next_tick() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    harness
        .lock()
        .agents
        .retain(|agent| agent["conversation_key"] != key.as_str());
    inbox.push(vendetta_protocol::Event::Agents);
    harness.lock().history = vec![json!({
        "conversation_key": key, "named": true, "title": "Owner name",
        "state": "exited", "provider": "omp"
    })];
    inbox.push(vendetta_protocol::Event::History);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].name.ends_with("/ Owner name"),
        "{}",
        router.state.topics[far].name
    );
}

#[test]
fn an_exited_agent_s_chat_reads_exited_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    {
        let mut harness = harness.lock();
        let gone = harness
            .agents
            .iter()
            .position(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        let mut entry = harness.agents.remove(gone);
        entry["exited"] = json!(true);
        harness.history = vec![entry];
        // As the app's chats: an exited one is renamed so.
        harness.silent_renames = true;
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].name.starts_with("■ "),
        "{}",
        router.state.topics[far].name
    );
    assert!(router.state.topics[far].closed);
}

#[test]
fn a_chat_whose_agent_is_only_unlisted_waits_for_its_turn() {
    // As while its worker is out of reach: no history says it exited.
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    harness
        .lock()
        .agents
        .retain(|agent| agent["conversation_key"] != key.as_str());
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(!router.state.topics[far].closed);
}

/// The `far` chat's agent is unlisted, and its history entry, which says it
/// exited, is returned for the caller to add.
fn unlist(harness: &Arc<Mutex<Harness>>, router: &Router, far: usize) -> serde_json::Value {
    let key = router.state.topics[far].conversation_key.clone();
    let mut harness = harness.lock();
    let gone = harness
        .agents
        .iter()
        .position(|agent| agent["conversation_key"] == key.as_str())
        .unwrap();
    let mut entry = harness.agents.remove(gone);
    entry["exited"] = json!(true);
    // As the app's chats: an exited one is renamed so.
    harness.silent_renames = true;
    entry
}

#[test]
fn an_exit_the_history_records_late_still_shows_before_the_rotation() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    router.left_retry = std::time::Duration::ZERO;
    let entry = unlist(&harness, &router, far);
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(!router.state.topics[far].closed);
    harness.lock().history = vec![entry];
    router.tick().unwrap();
    assert!(router.state.topics[far].closed);
}

#[test]
fn a_restart_does_not_end_its_chat_while_the_new_agent_is_unlisted() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    router.left_retry = std::time::Duration::ZERO;
    let entry = unlist(&harness, &router, far);
    let process = router.state.topics[far].process_key.clone();
    {
        let mut harness = harness.lock();
        harness.history = vec![entry];
        harness.ended.insert(process, "restarted");
    }
    inbox.push(vendetta_protocol::Event::Agents);
    // Past a whole round of the rotation too.
    for _ in 0..8 {
        router.tick().unwrap();
    }
    let topic = &router.state.topics[far];
    assert!(
        !topic.closed && !topic.name.starts_with("■ "),
        "{}",
        topic.name
    );
}

#[test]
fn a_restarted_idle_agent_stopped_at_once_reads_exited() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    let old = router.state.topics[far].process_key.clone();
    // Restarted, in the same state.
    {
        let mut harness = harness.lock();
        let agent = harness
            .agents
            .iter_mut()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        agent["process_key"] = json!("restarted-process");
        agent["id"] = json!("restarted");
        harness.ended.insert(old, "restarted");
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    // Then stopped.
    let entry = unlist(&harness, &router, far);
    {
        let mut harness = harness.lock();
        harness.history = vec![entry];
        harness.ended.insert("restarted-process".into(), "stopped");
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].closed,
        "{}",
        router.state.topics[far].name
    );
}

/// An exited chat renamed to `name` is put first once, then never again
/// until the next rename, whatever its platform makes of the name.
fn exited_rename_settles(name: &str, discord: bool) {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    harness
        .lock()
        .agents
        .retain(|agent| agent["conversation_key"] != key.as_str());
    harness.lock().status_enabled = discord;
    inbox.push(vendetta_protocol::Event::Agents);
    // Archived once under its own name first.
    for _ in 0..8 {
        router.tick().unwrap();
    }
    harness.lock().history = vec![json!({
        "conversation_key": key, "named": true, "title": name,
        "state": "exited", "provider": "omp"
    })];
    inbox.push(vendetta_protocol::Event::History);
    let all: Vec<usize> = (0..router.state.topics.len()).collect();
    let agents = router.discover_observed().unwrap();
    assert!(
        router.renamed_topics(&agents, &all, &[]).contains(&far),
        "not put first"
    );
    harness.lock().renamed.clear();
    router.tick().unwrap();
    let renames = harness.lock().renamed.len();
    assert!(renames <= 1, "{renames} renames");
    for _ in 0..3 {
        let agents = router.discover_observed().unwrap();
        assert!(
            !router.renamed_topics(&agents, &all, &[]).contains(&far),
            "put first again: {}",
            router.state.topics[far].name
        );
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().renamed.len(), renames, "renamed again");
    // The next rename puts it first again.
    harness.lock().history[0]["title"] = json!("Another name");
    inbox.push(vendetta_protocol::Event::History);
    let agents = router.discover_observed().unwrap();
    assert!(
        router.renamed_topics(&agents, &all, &[]).contains(&far),
        "next rename"
    );
}

#[test]
fn an_exited_chat_with_a_long_owner_name_is_put_first_once() {
    exited_rename_settles(&"Long name ".repeat(20), false);
}

#[test]
fn an_exited_chat_whose_owner_name_holds_a_control_character_is_put_first_once() {
    exited_rename_settles("Owner\u{7}name", false);
}

#[test]
fn an_exited_discord_chat_whose_name_stays_is_put_first_once() {
    exited_rename_settles("Owner name", true);
}

#[test]
fn an_exited_omp_chat_with_an_omp_styled_owner_name_is_put_first_once() {
    exited_rename_settles("π Owner name", false);
}

#[test]
fn a_chat_reports_each_listing_it_shows_once_it_read_what_the_agent_wrote() {
    let reports = |harness: &Arc<Mutex<Harness>>| {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "report_shown")
            .map(|(_, args)| args.clone())
            .collect::<Vec<_>>()
    };
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["updated_ms"] = json!(1);
    router.configure_alert_hold(true);
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(reports(&harness).is_empty(), "a running agent was reported");
    // The turn ends with a reply.
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("reply", "done")], false),
    );
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("idle");
        harness.agents[0]["updated_ms"] = json!(2);
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["done"]);
    assert_eq!(
        reports(&harness),
        [json!({"conversation_key": "conversation-a", "updated_ms": 2})]
    );
    // Each listing once, however often the chat rereads it.
    inbox.push(vendetta_protocol::Event::Transcript {
        process_key: "process-a".into(),
    });
    router.tick().unwrap();
    assert_eq!(reports(&harness).len(), 1);
    harness.lock().agents[0]["updated_ms"] = json!(3);
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(reports(&harness).len(), 2);
    // Without the worker's hold, nothing is reported.
    let (_directory, harness, mut router) = fixture("idle");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(reports(&harness).is_empty());
}

#[test]
fn an_agents_event_rereads_only_the_agents_whose_listing_changed() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        let mut other = agent("idle");
        other["id"] = json!("live-b");
        other["conversation_key"] = json!("conversation-b");
        other["process_key"] = json!("process-b");
        other["session_id"] = json!("session-b");
        other["pane"] = json!("%2");
        harness.agents.push(other);
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..4 {
        router.tick().unwrap();
    }
    harness.lock().calls.clear();
    harness.lock().agents[1]["title"] = json!("Renamed");
    inbox.push(vendetta_protocol::Event::Agents);
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let read: Vec<Value> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "read_agent_messages")
        .map(|(_, args)| args["id"].clone())
        .collect();
    assert!(read.contains(&json!("live-b")), "{read:?}");
    assert!(!read.contains(&json!("live-a")), "{read:?}");
}

#[test]
fn an_agents_event_asks_about_inactivity_only_for_agents_whose_listing_changed() {
    let asked = |harness: &Arc<Mutex<Harness>>| -> Vec<Value> {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "idle_agent_status")
            .map(|(_, args)| args["id"].clone())
            .collect()
    };
    // Inactivity applies to owner chats, such as Telegram's.
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    {
        let mut harness = harness.lock();
        let mut other = agent("idle");
        other["id"] = json!("live-b");
        other["conversation_key"] = json!("conversation-b");
        other["process_key"] = json!("process-b");
        other["session_id"] = json!("session-b");
        other["pane"] = json!("%2");
        harness.agents.push(other);
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let first = asked(&harness);
    assert!(
        first.contains(&json!("live-a")) && first.contains(&json!("live-b")),
        "{first:?}"
    );
    harness.lock().calls.clear();
    harness.lock().agents[1]["title"] = json!("Renamed");
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(asked(&harness), [json!("live-b")]);
    // An agent its listing shows running is not asked at all.
    harness.lock().calls.clear();
    harness.lock().agents[0]["state"] = json!("running");
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(asked(&harness).is_empty(), "{:?}", asked(&harness));
    // A resync forgets every inspection.
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().calls.clear();
    inbox.push(vendetta_protocol::Event::Resync);
    router.tick().unwrap();
    let resynced = asked(&harness);
    assert!(
        resynced.contains(&json!("live-a")) && resynced.contains(&json!("live-b")),
        "{resynced:?}"
    );
}

#[test]
fn events_skip_unchanged_core_reads_and_resume_exactly_on_change() {
    let (_directory, harness, mut router) = fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    router.tick().unwrap();
    harness.lock().calls.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(
        call_names(&harness).is_empty(),
        "{:?}",
        call_names(&harness)
    );

    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("reply", "hello")], false),
    );
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    inbox.push(vendetta_protocol::Event::Transcript {
        process_key: "other-process".into(),
    });
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    inbox.push(vendetta_protocol::Event::Transcript {
        process_key: "process-a".into(),
    });
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["hello"]);
    // Delivery revalidates its exact target; that read is never cached.
    assert!(call_names(&harness).contains(&"read_agent_messages".to_owned()));
    harness.lock().calls.clear();
    router.tick().unwrap();
    assert!(
        call_names(&harness).is_empty(),
        "{:?}",
        call_names(&harness)
    );

    harness.lock().calls.clear();
    harness.lock().agents[0]["title"] = json!("Renamed");
    router.tick().unwrap();
    assert!(call_names(&harness).is_empty());
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    let names = call_names(&harness);
    assert!(names.contains(&"list_agents".to_owned()), "{names:?}");
    assert!(
        names.contains(&"read_agent_messages".to_owned()),
        "{names:?}"
    );
    assert_eq!(replies(&harness), ["hello"]);

    harness.lock().calls.clear();
    inbox.push(vendetta_protocol::Event::Resync);
    router.tick().unwrap();
    assert!(call_names(&harness).contains(&"list_agents".to_owned()));
}

#[test]
fn failed_or_unchanged_reads_without_events_keep_today_s_per_tick_behavior() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().calls.clear();
    router.tick().unwrap();
    let names = call_names(&harness);
    assert!(names.contains(&"list_agents".to_owned()));
    assert!(names.contains(&"read_agent_messages".to_owned()));
}

/// A platform that sounds no alerts posts the worker's own word in its root chat, once,
/// and none of the others.
#[test]
fn the_workers_own_word_is_posted_where_alerts_do_not_sound() {
    let (_directory, harness, mut router) = fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let root = Destination {
        channel: "root".into(),
        thread: None,
        group: None,
    };
    harness.lock().root = Some(root.clone());
    router.tick().unwrap();
    let alert = |id: u64, text: &str, posted: bool| {
        json!({"id": id, "text": text, "sound": "ping", "conversation_key": null,
            "origin": {"kind": "process", "name": "vendetta"}, "set_ms": 1, "at_ms": 1,
            "state": "fired", "posted": posted})
    };
    harness.lock().alerts = vec![
        alert(2, "mac asks you", true),
        alert(1, "only sounds", false),
    ];
    for _ in 0..2 {
        inbox.push(vendetta_protocol::Event::Alerts);
        router.tick().unwrap();
    }
    let harness = harness.lock();
    let posted = |text: &str| {
        let sent = harness.sent.iter().zip(&harness.sent_chats);
        let told = sent.filter(|(sent, _)| sent.to_string().contains(text));
        told.map(|(_, chat)| chat.clone()).collect::<Vec<_>>()
    };
    assert_eq!(posted("mac asks you"), [root]);
    assert!(posted("only sounds").is_empty());
}

/// What another worker's alert told is not told again when that worker was away.
#[test]
fn an_alert_of_a_worker_that_was_away_is_told_once() {
    let (_directory, harness, mut router) = fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    harness.lock().root = Some(Destination {
        channel: "root".into(),
        thread: None,
        group: None,
    });
    let mut read = |alerts: Vec<Value>, fleet: &[&str]| {
        let workers: Vec<_> = fleet.iter().map(|id| json!({"id": id})).collect();
        harness.lock().alerts = alerts;
        harness.lock().workers = Some(json!({"workers": workers}));
        inbox.push(vendetta_protocol::Event::Alerts);
        router.tick().unwrap();
        let harness = harness.lock();
        let sent = harness.sent.iter().map(|sent| sent.to_string());
        sent.filter(|sent| sent.contains("mac asks you")).count()
    };
    let fired = |id: u64, at: i64| {
        json!({"id": id, "text": "mac asks you", "sound": "ping", "conversation_key": null,
            "origin": {"kind": "process", "name": "vendetta"}, "set_ms": 1, "at_ms": at,
            "state": "fired", "posted": true, "worker": "mac"})
    };
    let soon = chrono::Utc::now().timestamp_millis() + 600_000;
    let alert = |id: u64| fired(id, soon);
    assert_eq!(read(vec![], &["mac"]), 0);
    // First listed after the router began, but fired long before: no news.
    assert_eq!(read(vec![fired(9, 1)], &["mac"]), 0);
    assert_eq!(read(vec![alert(1)], &["mac"]), 1);
    for _ in 0..2 {
        assert_eq!(read(vec![], &["mac"]), 1);
        assert_eq!(read(vec![alert(1)], &["mac"]), 1);
    }
    // Another of its alerts is told as ever.
    assert_eq!(read(vec![alert(2), alert(1)], &["mac"]), 2);
    // Nothing is kept of a worker that left.
    assert_eq!(read(vec![], &[]), 2);
    assert_eq!(read(vec![alert(2)], &["mac"]), 3);
}

/// An agent beside [`agent`]'s.
fn second_agent() -> Value {
    let mut other = agent("idle");
    for (field, value) in [
        ("id", "live-b"),
        ("conversation_key", "conversation-b"),
        ("process_key", "process-b"),
        ("session_id", "session-b"),
        ("pane", "%2"),
    ] {
        other[field] = json!(value);
    }
    other
}

/// The history's entry of [`second_agent`] once it ended.
fn second_ended() -> Value {
    json!({"id": "h", "provider": "omp", "conversation_key": "conversation-b",
        "process_key": "process-b", "session_id": "session-b", "project": "project",
        "title": "Worker", "state": "exited", "updated_ms": 1})
}

/// The chat of conversation `key` as the transport was last told of it.
fn shown(harness: &Arc<Mutex<Harness>>, key: &str) -> crate::Chat {
    let harness = harness.lock();
    let mut chats = harness.chats.as_ref().unwrap().iter();
    let chat = chats.find(|chat| chat.conversation_key == key);
    chat.unwrap().clone()
}

/// A turn's end without transcripts reads the terminal and lists the agents again, partway
/// through a tick that began with an older listing: what the newer one says shows.
#[test]
fn a_listing_read_during_a_tick_shows_over_the_one_it_began_with() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["provider"] = json!("agy");
    harness.lock().agents.push(second_agent());
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..5 {
        router.tick().unwrap();
    }
    harness.lock().agents[0]["state"] = json!("idle");
    let mut muted = harness.lock().agents.clone();
    muted[1]["muted"] = json!(true);
    harness.lock().after_read = Some(muted);
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(harness.lock().after_read.is_none(), "no terminal was read");
    // The mute's own event finds nothing newer than that listing.
    inbox.push(vendetta_protocol::Event::Agents);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(shown(&harness, "conversation-b").muted);
}

/// The history changes while it is read, and says so before what was read is used.
#[test]
fn a_history_that_changes_while_it_is_read_shows_its_change() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents.push(second_agent());
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..5 {
        router.tick().unwrap();
    }
    harness.lock().agents.pop();
    harness.lock().history = vec![second_ended()];
    inbox.push(vendetta_protocol::Event::Agents);
    inbox.push(vendetta_protocol::Event::History);
    for _ in 0..5 {
        router.tick().unwrap();
    }
    assert!(!shown(&harness, "conversation-b").kept);
    let mut kept = second_ended();
    kept["kept"] = json!(true);
    let told = inbox.clone();
    let tell = Box::new(move || told.push(vendetta_protocol::Event::History));
    harness.lock().after_history = Some((vec![kept], tell));
    inbox.push(vendetta_protocol::Event::History);
    let agents = router.discover_observed().unwrap();
    router.sync_chats(&agents);
    assert!(
        harness.lock().after_history.is_none(),
        "no history was read"
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(shown(&harness, "conversation-b").kept);
}

/// What the chats show is worked out again for a change, never for a tick alone: a
/// router with thousands of chats does nothing for each while nothing happens.
#[test]
fn chats_are_worked_out_again_only_as_something_they_show_changes() {
    use vendetta_protocol::Event;
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents.push(second_agent());
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let shown = |key: &str| shown(&harness, key);
    let settle = |router: &mut Router| {
        for _ in 0..5 {
            router.tick().unwrap();
        }
        router.chats.stands.expect("nothing is left to work out")
    };
    let stood = settle(&mut router);
    assert_eq!(settle(&mut router), stood, "worked out by a quiet tick");
    // An event that changed no agent is no reason either.
    inbox.push(Event::Agents);
    assert_eq!(settle(&mut router), stood, "worked out for the same agents");

    // A live agent's listing.
    harness.lock().agents[0]["muted"] = json!(true);
    inbox.push(Event::Agents);
    router.tick().unwrap();
    assert!(shown("conversation-a").muted);

    // An exited one's history, as it goes and as it changes since.
    let entry = second_ended();
    harness.lock().agents.pop();
    harness.lock().history = vec![entry.clone()];
    inbox.push(Event::Agents);
    inbox.push(Event::History);
    settle(&mut router);
    assert!(!shown("conversation-b").kept);
    let mut kept = entry;
    kept["kept"] = json!(true);
    harness.lock().history = vec![kept];
    inbox.push(Event::History);
    router.tick().unwrap();
    assert!(shown("conversation-b").kept);
    settle(&mut router);

    // The state itself: a chat that is gone is not told of again.
    let gone = router
        .state
        .topics
        .iter()
        .position(|topic| topic.conversation_key == "conversation-b")
        .unwrap();
    router.state.topics[gone].deleted = true;
    router.save().unwrap();
    router.tick().unwrap();
    let told = harness.lock().chats.clone().unwrap();
    assert!(
        told.iter()
            .all(|it| it.conversation_key != "conversation-b")
    );

    // A flag set in a chat shows at once, and is watched until the listing has it.
    let chat = shown("conversation-a").destination;
    let (flag, off) = (crate::router::chats::Flag::Mute, false);
    router.flag_command(&chat, flag, off).unwrap();
    assert!(!shown("conversation-a").muted);
    assert!(router.chats.stands.is_none(), "it settles by time");
}

/// Its worker did not list the agent's harness: it shows once a worker does, though no
/// agent changed.
#[test]
fn an_agent_of_a_harness_listed_later_gets_its_chat_at_that_change() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut late = agent("idle");
    for (field, value) in [
        ("id", "live-late"),
        ("provider", "claude"),
        ("conversation_key", "conversation-late"),
        ("process_key", "process-late"),
        ("session_id", "session-late"),
        ("pane", "%99"),
    ] {
        late[field] = json!(value);
    }
    harness.lock().agents.push(late);
    let listed = crate::router::harness::fixture_harnesses();
    let others = listed.iter().filter(|harness| harness.id != "claude");
    router.configure_harnesses(vendetta_protocol::Harnesses::new(others.cloned().collect()));
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let shown = |router: &Router| {
        let mut topics = router.state.topics.iter();
        topics.any(|topic| topic.conversation_key == "conversation-late")
    };
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(!shown(&router));
    inbox.push(vendetta_protocol::Event::Harnesses);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(shown(&router));
}

/// Its computer has not told its harnesses yet: the agent is listed, so its chat stays open and
/// what is sent there waits, also with no history of it, and other chats go on.
#[test]
fn a_chat_whose_agents_harness_is_not_known_yet_stays_open_and_its_input_waits() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut other = agent("idle");
    for (field, value) in [
        ("id", "live-other"),
        ("provider", "claude"),
        ("conversation_key", "conversation-other"),
        ("process_key", "process-other"),
        ("session_id", "session-other"),
        ("pane", "%99"),
    ] {
        other[field] = json!(value);
    }
    harness.lock().agents.push(other);
    router.tick().unwrap();
    let key = harness.lock().agents[0]["conversation_key"].clone();
    let provider = harness.lock().agents[0]["provider"].clone();
    let open = |router: &Router, key: &Value| {
        let mut topics = router.state.topics.iter();
        topics.any(|topic| topic.conversation_key == *key && !topic.closed && !topic.deleted)
    };
    assert!(open(&router, &key));
    harness.lock().history.clear();
    let listed = crate::router::harness::fixture_harnesses();
    let others = listed
        .iter()
        .filter(|harness| harness.id != provider.as_str().unwrap());
    router.configure_harnesses(vendetta_protocol::Harnesses::new(others.cloned().collect()));
    update(&mut router, &harness, 1, "one sentinel", false);
    router.lost_wait = Duration::ZERO;
    router.absent_wait = Duration::ZERO;
    for _ in 0..5 {
        let _ = router.tick();
    }
    assert!(open(&router, &key));
    assert!(open(&router, &json!("conversation-other")));
    assert!(super::question_menus::sent_prompts(&harness).is_empty());
    // It has them now.
    router.harnesses_read = false;
    for wait in router.held_prompts.values_mut() {
        wait.wait.next_try = None;
    }
    for _ in 0..5 {
        let _ = router.tick();
    }
    assert!(open(&router, &key));
    assert_eq!(
        super::question_menus::sent_prompts(&harness),
        ["one sentinel"]
    );
}
