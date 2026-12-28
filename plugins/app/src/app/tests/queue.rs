//! Queued messages and when they go.
use super::*;

#[test]
fn queued_messages_wait_for_each_turn_and_stop_on_refusal() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = destination.thread.clone().unwrap();
    let add = |text: &str| {
        hub.lock()
            .edit_queue(&id, "add", None, Some(text), None)
            .unwrap()
            .unwrap()
    };
    let first = add("first");
    let second = add("second");
    let third = add("third");
    // Reorder and edit before anything is sent.
    hub.lock()
        .edit_queue(&id, "move", Some(third), None, Some(1))
        .unwrap();
    hub.lock()
        .edit_queue(&id, "edit", Some(third), Some("third, edited"), None)
        .unwrap();
    let texts = |app: &mut App| -> Vec<String> {
        app.poll(None, &[], &[])
            .unwrap()
            .iter()
            .filter_map(|update| update.text.clone())
            .collect()
    };
    // The agent is still running: nothing goes.
    assert!(texts(&mut app).is_empty());
    app.rename(&destination, "✓ vendetta / tests").unwrap();
    assert_eq!(texts(&mut app), ["first"]);
    // One at a time: the next waits for the agent to run and finish again.
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    app.rename(&destination, "▶ vendetta / tests").unwrap();
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    app.rename(&destination, "✓ vendetta / tests").unwrap();
    let next = app.poll(Some(offset), &[], &[]).unwrap();
    assert_eq!(next[0].text.as_deref(), Some("third, edited"));
    // A refused queued message stops the queue until the owner resumes it.
    let message = hub
        .lock()
        .flights
        .get(&id)
        .unwrap()
        .message
        .clone()
        .unwrap();
    app.acknowledge_input(&destination, &message, InputOutcome::Rejected)
        .unwrap();
    let queue = hub.lock().queue_json(&id);
    assert_eq!(queue["paused"], true);
    assert_eq!(queue["items"][0]["id"], second.to_string());
    let offset = next[0].sequence + 1;
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    hub.lock()
        .edit_queue(&id, "resume", None, None, None)
        .unwrap();
    assert_eq!(
        app.poll(Some(offset), &[], &[]).unwrap()[0].text.as_deref(),
        Some("second")
    );
    // Queued text never reaches persisted state.
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(!raw.contains("first") && !raw.contains("second"));
    let _ = first;
    // Removing a sent item is refused rather than guessed at.
    assert!(
        hub.lock()
            .edit_queue(&id, "remove", Some(first), None, None)
            .is_err()
    );
}

#[test]
fn a_queued_message_stops_sending_however_the_turn_ends() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = destination.thread.clone().unwrap();
    app.rename(&destination, "✓ vendetta / tests").unwrap();
    hub.lock()
        .edit_queue(&id, "add", None, Some("last"), None)
        .unwrap();
    assert_eq!(app.poll(None, &[], &[]).unwrap().len(), 1);
    assert!(hub.lock().queue_json(&id)["sending"].is_string());
    // The turn ends in a question rather than idle.
    app.rename(&destination, "▶ vendetta / tests").unwrap();
    app.rename(&destination, "? vendetta / tests").unwrap();
    assert!(hub.lock().queue_json(&id)["sending"].is_null());

    // A turn too quick to be seen running ends once the agent is not running.
    hub.lock()
        .edit_queue(&id, "add", None, Some("quick"), None)
        .unwrap();
    app.rename(&destination, "✓ vendetta / tests").unwrap();
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    // The first poll lets go of consumed input; the next sends the queued message.
    app.poll(Some(offset), &[], &[]).unwrap();
    assert_eq!(app.poll(Some(offset), &[], &[]).unwrap().len(), 1);
    assert!(hub.lock().queue_json(&id)["sending"].is_string());
    // Let go once its flight limit passes with the agent not running.
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !hub.lock().queue_json(&id)["sending"].is_null() {
        assert!(Instant::now() < deadline, "the quick turn never let go");
        std::thread::sleep(Duration::from_millis(5));
        app.poll(Some(offset), &[], &[]).unwrap();
    }
}

#[test]
fn a_manager_whose_team_works_takes_its_queued_message() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = destination.thread.clone().unwrap();
    hub.lock()
        .edit_queue(&id, "add", None, Some("next"), None)
        .unwrap();
    assert!(app.poll(None, &[], &[]).unwrap().is_empty());
    app.rename(&destination, "▷ vendetta / lead").unwrap();
    let sent = app.poll(None, &[], &[]).unwrap();
    assert_eq!(sent[0].text.as_deref(), Some("next"));
    let state = hub.lock();
    let meta = state.persisted.topics[&id].clone();
    assert_eq!(state.wire_topic(&meta).state, TopicState::TeamWorking);
}

/// Its device asks after it still, and hears it.
#[test]
fn an_outcome_after_a_restart_is_known_though_the_message_is_not() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    let destination = Destination {
        channel: CHANNEL.into(),
        thread: None,
        group: None,
    };
    let outcome = ledger::Outcome::Sent {
        message: "77".into(),
        outcome: None,
    };
    hub.lock().record_command("phone", "one", outcome).unwrap();
    assert!(
        app.acknowledge_input(&destination, "77", InputOutcome::Accepted)
            .is_err(),
        "no message here has that ID"
    );
    assert_eq!(
        hub.lock().command("phone", "one"),
        Some(ledger::Outcome::Sent {
            message: "77".into(),
            outcome: Some(wire::Outcome::Accepted)
        })
    );
}
