//! Saves are written once per effect: everything an effect depends on is on
//! disk when it runs, and a crash between that write and the effect replays
//! nothing.

use super::*;

const AGENTS: [&str; 4] = ["a", "b", "c", "d"];

fn titled(identity: &str, state: &str) -> Value {
    let mut agent = project_agent("project", identity);
    agent["title"] = json!(format!("Worker {identity}"));
    agent["state"] = json!(state);
    agent
}

/// Four running chats; the tick after the returned router's renames them all.
fn renaming() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("running");
    harness.lock().agents = AGENTS.iter().map(|id| titled(id, "running")).collect();
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), AGENTS.len());
    let mut guard = harness.lock();
    guard.effect_state = Some(directory.path().join("state.json"));
    for agent in &mut guard.agents {
        agent["state"] = json!("input");
    }
    drop(guard);
    (directory, harness, router)
}

fn parse(state: &Value) -> State {
    serde_json::from_value(state.clone()).unwrap()
}

fn renames(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .effect_states
        .iter()
        .filter_map(|(effect, state)| {
            Some((effect.strip_prefix("rename ")?.to_owned(), state.clone()))
        })
        .collect()
}

#[test]
fn each_rename_finds_its_intent_on_disk_with_the_renames_before_it_applied() {
    let (_directory, harness, mut router) = renaming();
    let before = router.store.writes;
    router.tick().unwrap();
    let renames = renames(&harness);
    assert_eq!(renames.len(), AGENTS.len());
    for (at, (name, disk)) in renames.iter().enumerate() {
        let disk = parse(disk);
        assert!(
            disk.topics
                .iter()
                .any(|topic| topic.rename.as_ref().and_then(|r| r.name.as_deref()) == Some(name)),
            "{name}: its intent was not written before it"
        );
        for (earlier, _) in &renames[..at] {
            assert!(
                disk.topics
                    .iter()
                    .any(|topic| &topic.name == earlier && topic.rename.is_none()),
                "{earlier}: applied in memory, not written"
            );
        }
    }
    // A rename's intent and its result, each written as it is saved, and
    // the tick's closing write; the saves between them add none.
    let writes = router.store.writes - before;
    assert!(writes <= 2 * AGENTS.len() + 1, "{writes} writes");
    let (_, reopened) = StateFile::open(router.store.path.clone()).unwrap();
    assert!(
        reopened
            .unwrap()
            .topics
            .iter()
            .all(|topic| topic.rename.is_none() && topic.name.starts_with("✓ "))
    );
}

#[test]
fn a_crash_at_a_rename_redoes_none_before_it_and_only_confirms_its_own() {
    let (_directory, harness, mut router) = renaming();
    router.tick().unwrap();
    let renames = renames(&harness);
    // Killed after the third rename's intent was written, before the rename.
    let (crashed, disk) = renames[2].clone();
    let directory = crate::router::harness::state_directory();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (mut store, _) = StateFile::open(directory.path().join("state.json")).unwrap();
    let mut disk = parse(&disk);
    // Its recheck is due.
    for topic in &mut disk.topics {
        if topic.rename.is_some() {
            topic.rename_after_ms = Some(0);
        }
    }
    store.save(&mut disk, true).unwrap();
    let restarted = Arc::new(Mutex::new(Harness {
        agents: harness.lock().agents.clone(),
        remote_name: Some(crashed.clone()),
        ..Harness::default()
    }));
    let mut router = reopen(&directory, &restarted);
    router.tick().unwrap();
    let restarted = restarted.lock();
    for (done, _) in &renames[..2] {
        assert!(
            !restarted.renamed.contains(done),
            "{done} was renamed again"
        );
    }
    assert!(
        !restarted.renamed.contains(&crashed),
        "the uncertain rename was replayed"
    );
    assert_eq!(restarted.confirmed_names, [crashed]);
    assert!(restarted.renamed.contains(&renames[3].0));
}

fn replying() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let mut guard = harness.lock();
    guard.effect_state = Some(directory.path().join("state.json"));
    guard.batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "one|two|three")], false),
    );
    drop(guard);
    (directory, harness, router)
}

fn reply_sends(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .effect_states
        .iter()
        .filter_map(|(effect, state)| {
            let text = effect.strip_prefix("send ")?;
            ["one", "two", "three"]
                .contains(&text)
                .then(|| (text.to_owned(), state.clone()))
        })
        .collect()
}

#[test]
fn each_reply_chunk_finds_its_claim_on_disk() {
    let (_directory, harness, mut router) = replying();
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["one", "two", "three"]);
    let sends = reply_sends(&harness);
    assert_eq!(sends.len(), 3);
    for (chunk, (text, raw)) in sends.iter().enumerate() {
        let disk = parse(raw);
        assert!(
            matches!(
                &disk.topics[0].pending,
                Some(Pending::Reply { chunk: claimed, .. }) if *claimed == chunk
            ),
            "{text}: {}",
            raw["topics"][0]["pending"]
        );
    }
}

#[test]
fn a_crash_at_a_reply_chunk_sends_none_again() {
    let (directory, harness, mut router) = replying();
    router.tick().unwrap();
    let (_, disk) = reply_sends(&harness)[1].clone();
    drop(router);
    // Killed after the second chunk's claim was written, before it was sent.
    let path = directory.path().join("state.json");
    fs::remove_file(&path).unwrap();
    let _ = fs::remove_file(StateFile::open(path.clone()).unwrap().0.cursors_path());
    let (mut store, _) = StateFile::open(path).unwrap();
    let mut disk = parse(&disk);
    store.save(&mut disk, true).unwrap();
    harness.lock().effect_state = None;
    let sent = harness.lock().sent.len();
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    router.tick().unwrap();
    let again: Vec<_> = sent_text(&harness)[sent..]
        .iter()
        .filter(|text| ["one", "two", "three"].contains(&text.as_str()))
        .cloned()
        .collect();
    assert!(again.is_empty(), "replayed {again:?}");
}

#[test]
fn a_sends_or_renames_result_is_written_at_once_and_other_saves_wait() {
    let (_directory, _harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let writes = router.store.writes;
    // Another effect's result waits for the next write.
    router.effect().unwrap();
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.save().unwrap();
    assert_eq!(router.store.writes, writes);
    // A send's is written as it is saved, and only that save.
    router.delivery().unwrap();
    assert_eq!(router.store.writes, writes + 1, "the send's intent");
    router.state.topics[0].pending = None;
    router.save().unwrap();
    assert_eq!(router.store.writes, writes + 2, "its result");
    let (_, disk) = StateFile::open(router.store.path.clone()).unwrap();
    assert!(disk.unwrap().topics[0].pending.is_none());
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.save().unwrap();
    assert_eq!(router.store.writes, writes + 2);
}

#[test]
fn a_transport_showing_from_memory_queues_its_writes_and_a_worker_effect_waits_for_them() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().shows_from_memory = true;
    router.tick().unwrap();
    // A delivery's intent and result are queued, not waited on.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.save().unwrap();
    router.delivery().unwrap();
    router.state.topics[0].pending = None;
    router.save().unwrap();
    // An effect on the worker finds all of it on disk first.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.save().unwrap();
    router
        .command("send_message", json!({"id": "a", "text": "hi"}), None)
        .ok();
    let (_, disk) = StateFile::open(router.store.path.clone()).unwrap();
    assert!(matches!(
        disk.unwrap().topics[0].pending,
        Some(Pending::Blocked)
    ));
    // And a write queued last reaches disk once the store goes.
    router.state.topics[0].pending = None;
    router.save().unwrap();
    router.commit().unwrap();
    let path = router.store.path.clone();
    drop(router);
    let (_, disk) = StateFile::open(path).unwrap();
    assert!(disk.unwrap().topics[0].pending.is_none());
}
