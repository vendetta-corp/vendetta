//! Read markers, unread counts, and cleared notices.
use super::*;

#[test]
fn read_markers_sync_and_drive_unread_counts() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let first = app
        .send_tracked(&destination, &rendered(json!({"text":"one"})))
        .unwrap();
    app.send(&destination, &rendered(json!({"text":"two"})))
        .unwrap();
    assert_eq!(hub.lock().unread(), 2);
    hub.lock()
        .mark_reads(&[(destination.thread.clone(), first.parse().unwrap())])
        .unwrap();
    assert_eq!(hub.lock().unread(), 1);
    assert!(hub.lock().owner_not_done(&destination));
}

#[test]
fn a_finished_tasks_reply_stays_on_the_badge_until_read() {
    let (_directory, hub, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    hub.lock().push = vec![sender];
    let task = topic(&mut app);
    let reply = app
        .send_tracked(
            &task,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 1);
    // The task's agent exits: the apps keep its chat listed while the reply is unread.
    app.rename(&task, "■ vendetta / tests").unwrap();
    let other = app.create("✓ vendetta / other", None).unwrap();
    app.send(&other, &rendered(json!({"text":"Here."})))
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 2);
    hub.lock()
        .mark_reads(&[(task.thread.clone(), reply.parse().unwrap())])
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 1);
}

#[test]
fn the_badge_counts_what_the_apps_hold_across_a_restart() {
    let (directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let first = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"one","format":"markdown"})),
        )
        .unwrap();
    app.send(
        &destination,
        &rendered(json!({"text":"two","format":"markdown"})),
    )
    .unwrap();
    // A Progress card counts as read, before and after.
    app.send(
        &destination,
        &rendered(json!({"text":"plan","format":"progress_card"})),
    )
    .unwrap();
    // Restarted: the hub holds no messages, but the apps still hold both.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    reopened.lock().push = vec![sender];
    let mut app = App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    assert_eq!(reopened.lock().unread(), 2);
    app.send(
        &destination,
        &rendered(json!({"text":"three","format":"markdown"})),
    )
    .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 3);
    reopened
        .lock()
        .mark_reads(&[(destination.thread.clone(), first.parse().unwrap())])
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 2);
    // Read anywhere, it stays read after the next restart too.
    let again = Hub::open(directory.path().to_path_buf()).unwrap();
    assert_eq!(again.lock().unread(), 2);
}

#[test]
fn many_chats_are_marked_read_at_once() {
    let (_directory, hub, mut app) = hub();
    let one = topic(&mut app);
    let first = app
        .send_tracked(&one, &rendered(json!({"text":"one"})))
        .unwrap();
    let two = app.create("✓ omp / Second", None).unwrap();
    let second = app
        .send_tracked(&two, &rendered(json!({"text":"two"})))
        .unwrap();
    assert_eq!(hub.lock().unread(), 2);
    hub.lock()
        .mark_reads(&[
            (one.thread.clone(), first.parse().unwrap()),
            (two.thread.clone(), second.parse().unwrap()),
            (Some("gone".into()), 9),
        ])
        .unwrap();
    assert_eq!(hub.lock().unread(), 0);
    assert!(!hub.lock().owner_not_done(&one));
    // Nor is the owner done while words of theirs wait in it.
    let id = one.thread.clone().unwrap();
    let queued = hub
        .lock()
        .edit_queue(&id, "add", None, Some("after the turn"), None)
        .unwrap();
    assert!(hub.lock().owner_not_done(&one));
    assert!(!hub.lock().owner_not_done(&two));
    hub.lock()
        .edit_queue(&id, "remove", queued, None, None)
        .unwrap();
    assert!(!hub.lock().owner_not_done(&one));
}

#[test]
fn the_badge_counts_unread_as_the_apps_do_and_reads_and_answers_clear_notices() {
    let (_directory, hub, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    hub.lock().push = vec![sender];
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let reply = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    let notice = receiver.try_recv().unwrap();
    // Titled as the app titles the chat, its project beneath, naming its message.
    assert_eq!(
        (
            notice.title.as_str(),
            notice.subtitle.as_deref(),
            notice.message.as_deref()
        ),
        ("tests", Some("vendetta"), Some(reply.as_str()))
    );
    assert_eq!(notice.badge, 1);
    let question = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"pick","format":"question",
                "reply_markup":{"inline_keyboard":[[{"text":"1","callback_data":"q:a:0:pick-0:0"}]]}})),
        )
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 2);
    // The root chat, history copies, and a timer yet to ring count for nothing.
    {
        let mut state = hub.lock();
        let mut root = wire::Message::new(
            "9".into(),
            None,
            Sender::Agent,
            1,
            Kind::Text,
            "root".into(),
        );
        root.alert = None;
        state.push_quiet(root);
        let mut copy = wire::Message::new(
            "10".into(),
            topic.clone(),
            Sender::Agent,
            1,
            Kind::Text,
            "old".into(),
        );
        copy.history = true;
        state.push_quiet(copy);
        assert_eq!(state.unread(), 2);
    }
    // Answered: that question's notice goes from every device, the badge stays.
    app.clear_keyboard(&destination, &question).unwrap();
    let clear = receiver.try_recv().unwrap();
    assert!(clear.is_clear());
    assert_eq!(
        clear.clear,
        [crate::apns::Cleared {
            topic: topic.clone(),
            upto: None,
            message: Some(question.clone())
        }]
    );
    assert_eq!(clear.badge, 2);
    // Read anywhere: that chat's notices go and the badge follows.
    let upto: u64 = question.parse().unwrap();
    hub.lock().mark_reads(&[(topic.clone(), upto)]).unwrap();
    let clear = receiver.try_recv().unwrap();
    assert_eq!(
        clear.clear,
        [crate::apns::Cleared {
            topic: topic.clone(),
            upto: Some(question.clone()),
            message: None
        }]
    );
    assert_eq!(clear.badge, 0);
    // A muted chat neither notifies nor counts: its messages are quiet, so
    // the apps, which count them themselves, do not either (#365).
    hub.lock().muted.insert(topic.clone().unwrap());
    let quiet = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Quiet.","format":"markdown"})),
        )
        .unwrap();
    assert!(receiver.try_recv().is_err());
    assert_eq!(hub.lock().unread(), 0);
    let stored = |id: &str| hub.lock().message(&topic, id).unwrap().clone();
    assert!(stored(&quiet).quiet, "a muted chat's message counts unread");
    // But for an approval, which only the owner answers.
    app.set_alerting(true);
    let approval = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Approval needed.","format":"plain"})),
        )
        .unwrap();
    app.set_alerting(false);
    assert!(receiver.try_recv().is_ok(), "the approval did not push");
    assert!(
        !stored(&approval).quiet,
        "the approval does not count unread"
    );
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"Quiet again.","format":"markdown"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    // Unmuted, what came while muted stays read: only the approval counts.
    hub.lock().muted.clear();
    assert_eq!(hub.lock().unread(), 1);
}

/// Each endpoint of a fleet numbers its chats itself, so a notice also names its chat's
/// `fleet_key`, as its `topic` event does: a device on another endpoint opens it by that.
#[test]
fn a_notice_names_its_chats_fleet_key() {
    let (_directory, hub, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    hub.lock().push = vec![sender];
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    app.send_tracked(&destination, &rendered(json!({"text":"one"})))
        .unwrap();
    assert_eq!(
        receiver.try_recv().unwrap().fleet_key,
        None,
        "not bound yet"
    );
    {
        let mut state = hub.lock();
        state.set_worker_id(Some("55e5406ca6170074".into()));
        state.set_chats(vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "conversation-a".to_owned(),
            ..Default::default()
        }]);
    }
    app.send_tracked(&destination, &rendered(json!({"text":"two"})))
        .unwrap();
    let notice = receiver.try_recv().unwrap();
    let state = hub.lock();
    let wire = state.wire_topic(state.topic(&chat).unwrap());
    assert!(wire.fleet_key.is_some());
    assert_eq!(notice.fleet_key, wire.fleet_key);
    assert_eq!(notice.topic.as_deref(), Some(chat.as_str()));
}

#[test]
fn a_worker_passes_its_reads_on_and_the_coordinators_app_reads_its_chats_up_to_them() {
    // A linked worker's app: each chat's marker by the key the fleet names it by.
    let (_worker_directory, worker, mut worker_app) = hub();
    let chat = topic(&mut worker_app);
    let read = worker_app
        .send_tracked(&chat, &rendered(json!({"text":"Seen there."})))
        .unwrap();
    let id = chat.thread.clone().unwrap();
    assert_eq!(
        worker.lock().fleet_reads(),
        None,
        "its own chats' keys name its worker"
    );
    worker.lock().set_worker_id(Some("w1".into()));
    worker
        .lock()
        .persisted
        .topics
        .get_mut(&id)
        .unwrap()
        .fleet_key = Some("K".into());
    worker
        .lock()
        .mark_reads(&[(Some(id), read.parse().unwrap())])
        .unwrap();
    let reads = worker.lock().fleet_reads().unwrap();
    assert_eq!(reads.get("K"), Some(&read.parse().unwrap()));

    // The coordinator's app holds the same chat, its copies landing a moment later.
    let (_directory, coordinator, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    coordinator.lock().push = vec![sender];
    let same = topic(&mut app);
    let other = topic(&mut app);
    let first = app
        .send_tracked(&same, &rendered(json!({"text":"one"})))
        .unwrap();
    let second = app
        .send_tracked(&same, &rendered(json!({"text":"two"})))
        .unwrap();
    app.send(&other, &rendered(json!({"text":"elsewhere"})))
        .unwrap();
    while receiver.try_recv().is_ok() {}
    let same_id = same.thread.clone().unwrap();
    coordinator
        .lock()
        .persisted
        .topics
        .get_mut(&same_id)
        .unwrap()
        .fleet_key = Some("K".into());
    assert_eq!(coordinator.lock().unread(), 3);
    let marker = |id: &str, ms: i64| (id.parse::<u64>().unwrap() as i64 + ms * 1000) as u64;

    // Read well before its copies landed: nothing moves, and no device hears of it.
    let early = vendetta_protocol_rt::app_reads::Reads::from([("K".into(), marker(&first, -3000))]);
    coordinator.lock().take_fleet_reads(&early).unwrap();
    assert_eq!(coordinator.lock().unread(), 3);
    assert!(receiver.try_recv().is_err());
    // Read as its last copy landed there, a moment before here: that chat is read,
    // every device clears it, and the badge counts only the other chat.
    let seen = vendetta_protocol_rt::app_reads::Reads::from([("K".into(), marker(&second, -1))]);
    coordinator.lock().take_fleet_reads(&seen).unwrap();
    assert_eq!(coordinator.lock().unread(), 1);
    let clear = receiver.try_recv().unwrap();
    assert!(clear.is_clear());
    assert_eq!(clear.badge, 1);
    // A marker past what landed here reads only that: what lands later stays unread.
    let ahead = vendetta_protocol_rt::app_reads::Reads::from([("K".into(), u64::MAX / 2)]);
    coordinator.lock().take_fleet_reads(&ahead).unwrap();
    app.send(&same, &rendered(json!({"text":"later"}))).unwrap();
    assert_eq!(coordinator.lock().unread(), 2);
}

#[test]
fn a_chat_deleted_on_a_worker_reads_up_to_its_last_message_on_the_coordinators_app() {
    // Deleted on the worker with two messages never read: let go, not left unread.
    let (_worker_directory, worker, mut worker_app) = hub();
    let chat = topic(&mut worker_app);
    let read = worker_app
        .send_tracked(&chat, &rendered(json!({"text":"read"})))
        .unwrap();
    worker_app
        .send(&chat, &rendered(json!({"text":"one"})))
        .unwrap();
    let last = worker_app
        .send_tracked(&chat, &rendered(json!({"text":"two"})))
        .unwrap();
    let id = chat.thread.clone().unwrap();
    worker.lock().set_worker_id(Some("w1".into()));
    worker
        .lock()
        .persisted
        .topics
        .get_mut(&id)
        .unwrap()
        .fleet_key = Some("K".into());
    worker
        .lock()
        .mark_reads(&[(Some(id), read.parse().unwrap())])
        .unwrap();
    worker_app.delete_topic(&chat).unwrap();
    assert_eq!(worker.lock().unread(), 0);
    let reads = worker.lock().fleet_reads().unwrap();
    assert_eq!(reads.get("K"), Some(&last.parse().unwrap()));

    // The coordinator's app keeps that chat: none of it counts there either.
    let (_directory, coordinator, mut app) = hub();
    let same = topic(&mut app);
    for text in ["read", "one", "two"] {
        app.send(&same, &rendered(json!({ "text": text }))).unwrap();
    }
    let same_id = same.thread.clone().unwrap();
    coordinator
        .lock()
        .persisted
        .topics
        .get_mut(&same_id)
        .unwrap()
        .fleet_key = Some("K".into());
    assert_eq!(coordinator.lock().unread(), 3);
    coordinator.lock().take_fleet_reads(&reads).unwrap();
    assert_eq!(coordinator.lock().unread(), 0);
}

#[test]
fn a_quiet_turns_reply_logs_why_it_did_not_push() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let reply = |text: &str| {
        wire::Message::new(
            "1".into(),
            destination.thread.clone(),
            Sender::Agent,
            0,
            Kind::Text,
            text.into(),
        )
    };
    let mut state = hub.lock();
    assert_eq!(
        quiet_turn_skip(&state, &reply("done")),
        None,
        "no device waits"
    );
    let (sender, _receiver) = std::sync::mpsc::sync_channel(16);
    state.push = vec![sender];
    assert_eq!(
        quiet_turn_skip(&state, &reply("done")),
        Some(format!(
            "App push skipped for topic {}: quiet turn",
            destination.thread.clone().unwrap()
        ))
    );
    let mut progress = reply("working");
    progress.format = TextFormat::Progress;
    assert_eq!(
        quiet_turn_skip(&state, &progress),
        None,
        "never pushed anyway"
    );
}

#[test]
fn only_a_final_reply_is_routine_and_quiet_or_progress_never_counts_unread() {
    let reply = || {
        let mut message = wire::Message::new(
            "1".into(),
            None,
            Sender::Agent,
            1,
            Kind::Text,
            "Done.".into(),
        );
        message.format = TextFormat::Markdown;
        message
    };
    assert!(reads::is_final_reply(&reply(), false, false));
    assert!(!reads::is_final_reply(&reply(), true, false), "a note");
    assert!(
        !reads::is_final_reply(&reply(), false, true),
        "an alerting update"
    );
    let mut progress = reply();
    progress.responses = vec!["Working".into()];
    assert!(!reads::is_final_reply(&progress, false, false));
    assert!(!reads::counts_unread(&progress));
    let mut running = reply();
    running.format = TextFormat::Progress;
    assert!(!reads::counts_unread(&running));
    let mut quiet = reply();
    quiet.quiet = true;
    assert!(!reads::counts_unread(&quiet));
    assert!(reads::counts_unread(&reply()));
}

#[test]
fn everything_a_quiet_turn_sends_but_an_alert_is_quiet_and_its_final_reply_routine() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    app.set_quiet(true);
    app.set_routine(true);
    let stored = |id: &str| hub.lock().message(&topic, id).unwrap().clone();
    let reply = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    let footer = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Tasks","format":"styled"})),
        )
        .unwrap();
    assert!(stored(&reply).quiet && stored(&reply).routine);
    assert!(stored(&footer).quiet && !stored(&footer).routine);
    assert_eq!(hub.lock().unread(), 0);
    // A quiet schedule's reply is as quiet and no routine one.
    app.set_routine(false);
    let scheduled = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Scheduled.","format":"markdown"})),
        )
        .unwrap();
    assert!(stored(&scheduled).quiet && !stored(&scheduled).routine);
    // A send that failed before it reset them leaves nothing set: a new tick does.
    app.set_quiet(true);
    app.set_routine(true);
    crate::Transport::new_tick(&mut app);
    let next = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Next.","format":"markdown"})),
        )
        .unwrap();
    assert!(!stored(&next).quiet && !stored(&next).routine);
    // A muted chat's server notice counts nothing either.
    let key = topic.clone().unwrap();
    hub.lock().muted.insert(key.clone());
    hub.lock().notice(&key, "Starting.");
    assert_eq!(hub.lock().unread(), 0);
}
