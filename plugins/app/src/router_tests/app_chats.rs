//! App chats through the router: muted and kept chats, references, quiet turns, and auto-delete.

use super::*;

#[test]
fn app_chats_show_muted_and_stay_quiet_but_for_alerts() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["muted"], false);
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    let topic = app_topic(&hub);
    assert_eq!(topic["muted"], true);
    assert!(
        hub.lock().recorded().iter().any(|(_, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            event["type"] == "topic" && event["topic"]["muted"] == true
        }),
        "every device hears of it"
    );
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Finished quietly.")], false),
    );
    router.tick().unwrap();
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "Finished quietly.")
    );
    assert!(receiver.try_recv().is_err(), "no push for a muted chat");
    assert_eq!(hub.lock().unread(), 0, "the badge leaves it out");
    let destination = router.state.topics[0].destination.clone().unwrap();
    router
        .transport
        .unrecorded()
        .alert(
            Some(&destination),
            7,
            "Time to look",
            crate::app_wire::AlertSound::Bell,
            None,
            None,
        )
        .unwrap();
    let alert = receiver.try_recv().expect("an alert still sounds");
    assert_eq!(alert.badge, 0);
    // So does a team member's approval, which only the owner answers: its card
    // where the app has buttons for it, else the notice. One the owner muted
    // alone stays silent.
    for (buttons, member) in [(false, true), (true, true), (false, false), (true, false)] {
        {
            let mut h = harness.lock();
            h.approval_buttons = buttons;
            h.agents[0]["managers"] = if member {
                json!(["conversation-lead"])
            } else {
                json!([])
            };
        }
        {
            let mut h = harness.lock();
            h.agents[0]["state"] = json!("approval");
            h.approvals = vec![json!({"id": format!("{buttons:<32}").replace(' ', "a"),
                "tool": "Bash", "input": {"command": "rm -f build.log"}, "reason": null})];
        }
        router.tick().unwrap();
        let pushed: Vec<_> = receiver
            .try_iter()
            .filter(|push| !push.is_clear())
            .collect();
        assert_eq!(!pushed.is_empty(), member, "{buttons} {member}: {pushed:?}");
        {
            let mut h = harness.lock();
            h.agents[0]["state"] = json!("idle");
            h.approvals.clear();
        }
        router.tick().unwrap();
        let after: Vec<_> = receiver
            .try_iter()
            .filter(|push| !push.is_clear())
            .collect();
        assert!(after.is_empty(), "only the approval sounds: {after:?}");
    }
    harness.lock().agents[0]["muted"] = json!(false);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["muted"], false);
    assert!(hub.lock().unread() > 0, "unmuted, its unread counts again");
}

#[test]
fn app_final_replies_carry_their_anchor() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let long = format!(
        "{}\n\nThe end.",
        "A paragraph of the reply.\n\n".repeat(1600)
    );
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &format!("  {long}  "))], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let messages = app_messages(&hub);
    let live: Vec<&Value> = messages
        .iter()
        .filter(|message| message["format"] == "markdown")
        .collect();
    assert!(live.len() > 1, "a long reply comes in parts");
    assert_eq!(
        live[0]["anchor"],
        vendetta_protocol::reference::reply_anchor(&long)
    );
    assert!(live[1..].iter().all(|part| part.get("anchor").is_none()));
}

#[test]
fn app_messages_list_references_with_their_chats() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let reply = reference_to("Done.");
    let elsewhere = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-z"),
        None,
    );
    let text = format!("See [it]({reply}) and [that]({elsewhere}).");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &text)], false),
    );
    router.tick().unwrap();
    let message = app_messages(&hub)
        .into_iter()
        .find(|message| message["text"] == text)
        .unwrap();
    assert_eq!(
        message["refs"],
        json!([
            {"link": reply, "topic": topic,
             "anchor": vendetta_protocol::reference::reply_anchor("Done.")},
            {"link": elsewhere},
        ])
    );
    assert_eq!(message["links"], Value::Null, "not web links");
}

#[test]
fn app_quiet_turns_push_nothing_for_their_reply_but_do_for_their_question() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    harness.lock().agents[0]["quiet"] = json!(true);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Quiet relay reply.")], false),
    );
    router.tick().unwrap();
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "Quiet relay reply."),
        "the reply shows"
    );
    assert!(receiver.try_recv().is_err(), "no push for a quiet reply");
    assert_eq!(hub.lock().unread(), 0, "a quiet reply never counts unread");
    harness.lock().agents[0]["state"] = json!("input");
    pending_question(&harness);
    router.tick().unwrap();
    let push = receiver.try_recv().expect("a quiet turn's question pushes");
    assert!(push.question, "{push:?}");
}

#[test]
fn app_flagged_team_update_and_owner_prompt_push_while_foreground_home_suppresses() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();

    // Case 1: team-update turn starts quiet, then manager flags it (`vendetta agent notify`),
    // so `quiet` becomes false before the turn's reply is read and pushed.
    harness.lock().agents[0]["quiet"] = json!(true);
    router.tick().unwrap();
    harness.lock().agents[0]["quiet"] = json!(false);
    harness.lock().agents[0]["flagged"] = json!(true);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("c1", &[("m1", "Flagged manager reply.")], false),
    );
    router.tick().unwrap();
    let push = receiver
        .try_recv()
        .expect("flagged team-update reply pushes");
    assert_eq!(push.body, "Flagged manager reply.");
    assert!(push.rings(), "{push:?}");
    harness.lock().agents[0]["flagged"] = json!(false);

    // Case 3: any connected device on Home (`foreground` -> `None`) suppresses pushes.
    hub.lock().set_foreground(1, true, None);
    harness.lock().batches.insert(
        Some("c1".into()),
        batch("c2", &[("m2", "Suppressed while Home foreground.")], false),
    );
    router.tick().unwrap();
    assert!(
        receiver.try_recv().is_err(),
        "foreground Home connection suppresses push"
    );

    // An expired foreground claim no longer suppresses pushes.
    let expired =
        std::time::Instant::now() - crate::app::FOREGROUND_TTL - std::time::Duration::from_secs(1);
    hub.lock().set_foreground_at(1, true, None, expired);
    harness.lock().batches.insert(
        Some("c2".into()),
        batch("c3", &[("m3", "After foreground expires.")], false),
    );
    router.tick().unwrap();
    let push = receiver
        .try_recv()
        .expect("reply pushes once foreground claim expires");
    assert_eq!(push.body, "After foreground expires.");
    assert!(!push.rings(), "any other reply is silent");
    assert!(hub.lock().foreground.is_empty(), "expired claim pruned");
}

#[test]
fn a_muted_chats_flagged_reply_pushes_nothing() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    harness.lock().agents[0]["flagged"] = json!(true);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("c1", &[("m1", "Flagged, muted.")], false),
    );
    router.tick().unwrap();
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "Flagged, muted.")
    );
    assert!(receiver.try_recv().is_err(), "it lands without a push");
}

#[test]
fn auto_delete_removes_the_app_chat_as_a_manual_delete_does() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker",
            "exited":true,"kept":false,"deletes_ms":1_700_000_000_000_i64})];
    }
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["deletes_ms"], 1_700_000_000_000_i64);
    assert_eq!(app_topic(&hub)["kept"], false);
    let cursor = hub.lock().seq;
    harness.lock().history.clear();
    local_request(&mut router, &harness, DeletionState::Ready);
    router.tick().unwrap();
    assert!(router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    let state = hub.lock();
    assert!(state.topic(&topic).is_none());
    assert!(state.recorded().iter().any(|(seq, event)| {
        let event: Value = serde_json::from_str(event).unwrap();
        *seq > cursor && event["type"] == "topic_deleted" && event["topic"] == topic
    }));
}

#[test]
fn app_chats_show_kept_and_when_auto_delete_removes_them() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["kept"], false);
    assert!(app_topic(&hub).get("deletes_ms").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["kept"] = json!(true);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["kept"], true);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["kept"] == true
        }),
        "every device hears of it"
    );
}

const DESK: &str = "00112233aabbccdd";

/// The agent runs on the worker `desk`, as the coordinator's app has its keys.
fn on_desk(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    for (field, kind) in [
        ("conversation_key", "conversation"),
        ("process_key", "process"),
    ] {
        let own = match kind {
            "process" => vendetta_protocol::process_key("boot", "omp", 7, "1"),
            _ => vendetta_protocol::serialized_key(kind, &["omp", "session-a"]),
        };
        h.agents[0][field] = json!(vendetta_protocol::worker_key(DESK, &own).unwrap());
    }
}

fn name_desk(hub: &crate::app::Hub) {
    let mut state = hub.lock();
    state.set_worker_names(vec![DESK.into()], vec!["desk".into()]);
}

#[test]
fn app_chats_name_the_coordinator_worker_their_agent_runs_on() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    on_desk(&harness);
    router.tick().unwrap();
    // Its key says where it runs; the name comes with the fleet's workers.
    assert!(app_topic(&hub).get("worker").is_none());
    name_desk(&hub);
    assert_eq!(
        app_topic(&hub)["worker"],
        json!({"id": DESK, "name": "desk"})
    );
    // Whichever worker the app is relayed to.
    hub.lock()
        .set_own_worker(Some(crate::app_wire::TopicWorker {
            id: "8899aabbccddeeff".into(),
            name: "vm".into(),
        }));
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["worker"]["name"], "desk");
    let cursor = hub.lock().seq;
    // A fleet entry names its worker, with that worker's pid and pane.
    harness.lock().agents[0]["worker"] = json!({"id": "8899aabbccddeeff", "name": "vm", "pid": 41, "pane": "%0", "window": "@1", "session": "$0"});
    router.tick().unwrap();
    assert_eq!(
        app_topic(&hub)["worker"],
        json!({"id": "8899aabbccddeeff", "name": "vm"})
    );
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["worker"]["name"] == "vm"
        }),
        "every device hears of it"
    );
}

#[test]
fn a_workers_own_app_names_its_own_chats_with_itself() {
    let (_directory, _harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert!(
        app_topic(&hub).get("worker").is_none(),
        "off a coordinator: none"
    );
    let cursor = hub.lock().seq;
    let arch = crate::app_wire::TopicWorker {
        id: "00112233aabbccdd".into(),
        name: "arch".into(),
    };
    hub.lock().set_self_worker(Some(arch.clone()));
    assert_eq!(app_topic(&hub)["worker"]["name"], "arch");
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["worker"]["name"] == "arch"
        }),
        "every device hears of it"
    );
    hub.lock().set_self_worker(None);
    assert!(app_topic(&hub).get("worker").is_none());
}

#[test]
fn a_chat_keeps_the_worker_it_last_named_once_the_listings_lack_it() {
    for own in [true, false] {
        let (_directory, harness, hub, mut router) = app_fixture("idle");
        on_desk(&harness);
        router.tick().unwrap();
        name_desk(&hub);
        assert_eq!(app_topic(&hub)["worker"]["name"], "desk");
        // Its agent gone: its history lists it with no worker's name, or a chat
        // is listed nowhere: it keeps the worker its key names.
        let mut harness = harness.lock();
        let key = harness.agents[0]["conversation_key"].clone();
        harness.agents.clear();
        if own {
            harness.history = vec![json!({"conversation_key": key, "title": "Fix"})];
        }
        drop(harness);
        router.tick().unwrap();
        let topic = app_topic(&hub);
        assert_eq!(topic["worker"]["name"], "desk", "{topic}");
    }
}

#[test]
fn app_chats_show_a_session_waiting_to_reload_for_new_tools() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], false);
    let cursor = hub.lock().seq;
    // Any plugin's mark: the core names none.
    harness.lock().agents[0]["annotations"] = json!({"some-plugin": {"reload_pending": true}});
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], true);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["reload_pending"] == true
        }),
        "every device hears of it"
    );
    harness.lock().agents[0]["annotations"] = json!({});
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], false);
}

#[test]
fn app_chats_show_since_when_a_status_went_stale() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stale_ms").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["state"] = json!("unknown");
    harness.lock().agents[0]["bridge_stale_ms"] = json!(1_000);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["stale_ms"], 1_000);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["stale_ms"] == 1_000
        }),
        "every device hears of it"
    );
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().agents[0]
        .as_object_mut()
        .unwrap()
        .remove("bridge_stale_ms");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stale_ms").is_none());
}

#[test]
fn app_chats_show_background_work_since_their_turn_ended() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("background").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["background"] = json!({"jobs": 2, "since_ms": 3_000});
    router.tick().unwrap();
    assert_eq!(
        app_topic(&hub)["background"],
        json!({"jobs": 2, "since_ms": 3_000})
    );
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["background"]["jobs"] == 2
        }),
        "every device hears of it"
    );
    // Its jobs ended: the turn's end is the chat's state again.
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().agents[0]
        .as_object_mut()
        .unwrap()
        .remove("background");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("background").is_none());
}

#[test]
fn app_chats_show_when_their_running_turn_began() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("turn_started_ms").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["turn_started_ms"] = json!(4_000);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["turn_started_ms"], json!(4_000));
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["turn_started_ms"] == 4_000
        }),
        "every device hears of it"
    );
    // Ended: no turn start, and none for a state other than running.
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("turn_started_ms").is_none());
}

#[test]
fn app_chats_show_since_when_a_stop_has_not_ended_their_agent() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stopping_ms").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["stopping_ms"] = json!(2_000);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["stopping_ms"], 2_000);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["stopping_ms"] == 2_000
        }),
        "every device hears of it"
    );
    harness.lock().agents[0]
        .as_object_mut()
        .unwrap()
        .remove("stopping_ms");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stopping_ms").is_none());
}

#[test]
fn app_chats_show_an_agent_on_an_older_build() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stale_build").is_none());
    harness.lock().agents[0]["stale_build"] = json!({"running": "2.1.330", "installed": "2.1.334"});
    router.tick().unwrap();
    assert_eq!(
        app_topic(&hub)["stale_build"],
        json!({"running": "2.1.330", "installed": "2.1.334"})
    );
    harness.lock().agents[0]
        .as_object_mut()
        .unwrap()
        .remove("stale_build");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("stale_build").is_none());
}

/// A chat deleted while its computer is off says so on every device until that is settled.
#[test]
fn app_chats_show_a_deletion_that_waits() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert!(app_topic(&hub).get("deletion").is_none());
    let one = |state: &str| {
        json!({"conversation_key": "conversation-a", "asked_ms": 1, "state": state,
            "computer": "mini", "reason": (state == "refused").then_some("It is working")})
    };
    for (state, expected) in [
        ("waits", json!({"state": "waits", "computer": "mini"})),
        (
            "refused",
            json!({"state": "refused", "computer": "mini", "reason": "It is working"}),
        ),
    ] {
        harness.lock().waiting_deletions = vec![one(state)];
        router.tick().unwrap();
        assert_eq!(app_topic(&hub)["deletion"], expected);
    }
    harness.lock().waiting_deletions.clear();
    router.tick().unwrap();
    assert!(app_topic(&hub).get("deletion").is_none());
}

#[test]
fn a_device_in_command_mode_marks_its_master_sends_and_hears_no_other_chats_pushes() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let hash = vendetta_protocol::reference::conversation_hash("conversation-a");
    {
        let mut state = hub.lock();
        state.devices.insert(1, "device-a".into());
        state.devices.insert(2, "device-b".into());
        state.set_command(1, true, None);
        assert_eq!(
            state.command_marker(1, None).as_deref(),
            Some("[Vendetta command mode: the owner hears your reply aloud.]")
        );
        state.set_command(1, true, Some(hash.clone()));
        assert_eq!(
            state.command_marker(1, None).unwrap(),
            format!(
                "[Vendetta command mode: the owner hears your reply aloud. Looking at \"Worker\" (vendetta://conversation/{hash}).]"
            )
        );
        // Another agent's chat, and a device not in command mode, get no marker.
        assert!(state.command_marker(1, Some(&topic)).is_none());
        assert!(state.command_marker(2, None).is_none());
    }
    // The router puts the marker before the prompt and the feed's notice after it.
    let marker = hub.lock().command_marker(1, None);
    let notice = format!(
        "{}\n\n- \"Fix\" exited.",
        vendetta_protocol::rpc::agents::COMMAND_FEED_PENDING
    );
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: marker.clone(),
        postscript: Some(notice.clone()),
        client_id: "client-marked".into(),
        device: None,
        topic: Some(topic.clone()),
        text: Some("What's going on?".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap();
    router.tick().unwrap();
    let sent = harness
        .lock()
        .calls
        .iter()
        .rev()
        .find(|(name, _)| name == "send_message")
        .map(|(_, args)| args["text"].clone())
        .unwrap();
    assert_eq!(
        sent,
        format!("{}\nWhat's going on?\n\n{notice}", marker.unwrap())
    );
    let shown = app_messages(&hub)
        .into_iter()
        .find(|message| message["client_id"] == "client-marked")
        .unwrap();
    assert_eq!(
        shown["text"], "What's going on?",
        "the chat shows the owner's words"
    );
    // Another chat's reply pushes to every device but the one in command mode.
    let _ = receiver.try_iter().count();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Finished.")], false),
    );
    router.tick().unwrap();
    let pushed: Vec<_> = receiver
        .try_iter()
        .filter(|push| !push.is_clear())
        .collect();
    assert!(!pushed.is_empty());
    assert!(
        pushed
            .iter()
            .all(|push| push.except.contains(&"device-a".to_owned()))
    );
    assert!(
        pushed
            .iter()
            .all(|push| !push.except.contains(&"device-b".to_owned()))
    );
    hub.lock().set_command(1, false, None);
    assert!(hub.lock().command_devices().is_empty());
}

#[test]
fn a_removed_workers_chats_leave_the_coordinators_app_and_come_back_with_it() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (vm, other) = ("8899aabbccddeeff", "00112233aabbccdd");
    let inner = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    {
        let mut h = harness.lock();
        h.agents[0]["conversation_key"] = json!(vendetta_protocol::worker_key(vm, &inner).unwrap());
        h.agents[0]["worker"] = json!({"id": vm, "name": "vm", "pid": 41, "pane": "%0", "window": "@1", "session": "$0"});
    }
    router.tick().unwrap();
    let listed = |hub: &std::sync::Arc<crate::app::Hub>| {
        hub.lock().snapshot_json()["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|topic| {
                topic["worker"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    let enrolled = |hub: &std::sync::Arc<crate::app::Hub>, ids: &[&str], names: &[&str]| {
        let mut state = hub.lock();
        state.worker_ids = ids.iter().map(|id| (*id).to_owned()).collect();
        state.worker_names = names.iter().map(|name| (*name).to_owned()).collect();
    };
    enrolled(&hub, &[other, vm], &["desk", "vm"]);
    assert_eq!(listed(&hub), ["vm"]);
    // Removed: its agent leaves the listings, and its chat the snapshot.
    harness.lock().agents.clear();
    router.tick().unwrap();
    enrolled(&hub, &[other], &["desk"]);
    assert!(listed(&hub).is_empty(), "{:?}", listed(&hub));
    // Joining again under its id: its chat is back, still vm's, never the relay's.
    enrolled(&hub, &[other, vm], &["desk", "vm"]);
    assert_eq!(listed(&hub), ["vm"]);
}

#[test]
fn another_workers_chat_never_shows_its_id_as_its_name_and_is_named_once_known() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let vm = "90f3161ee73892d5";
    let inner = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    harness.lock().agents[0]["conversation_key"] =
        json!(vendetta_protocol::worker_key(vm, &inner).unwrap());
    router.tick().unwrap();
    // Its agent unlisted, as when vm is out of reach, before the first poll named the workers.
    harness.lock().agents.clear();
    router.tick().unwrap();
    let worker = |hub: &std::sync::Arc<crate::app::Hub>| {
        hub.lock().snapshot_json()["topics"][0]["worker"].clone()
    };
    assert_eq!(
        worker(&hub),
        Value::Null,
        "named by its id: {}",
        worker(&hub)
    );
    let seq = hub.lock().seq;
    hub.lock()
        .set_worker_names(vec![vm.to_owned()], vec!["vm".to_owned()]);
    assert_eq!(worker(&hub)["name"], "vm");
    // And told: the chat goes out again with its worker's name.
    let state = hub.lock();
    let told: Vec<Value> = state
        .events_after(&state.epoch.clone(), seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "topic")
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["topic"]["worker"]["name"], "vm");
    assert!(!told[0].to_string().contains(&format!("\"name\":\"{vm}\"")));
}

#[test]
fn a_chat_no_listing_binds_yet_keeps_its_fleet_key() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let vm = "90f3161ee73892d5";
    let inner = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    harness.lock().agents[0]["conversation_key"] =
        json!(vendetta_protocol::worker_key(vm, &inner).unwrap());
    router.tick().unwrap();
    let key = |hub: &crate::app::Hub| hub.lock().snapshot_json()["topics"][0]["fleet_key"].clone();
    let bound = key(&hub);
    assert!(bound.is_string(), "{bound}");
    drop(router);
    // Started again, as a coordinator back up: no listing has bound the chat yet.
    let restarted = crate::app::Hub::open(directory.path().to_path_buf()).unwrap();
    assert_eq!(key(&restarted), bound);
}

/// What the owner sent and pressed just before their chat changes project group is taken after it,
/// in the same tick: each arrives, once.
#[test]
fn what_was_sent_as_its_chat_changes_group_arrives_once() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    let topic = app_topic(&hub);
    let (id, group) = (topic["id"].as_str().unwrap(), topic["group"].clone());
    let send = |text: &str| {
        hub.submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: format!("client-{text}"),
            device: None,
            topic: Some(id.into()),
            text: Some(text.into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap()
    };
    let shown = |id: &str| {
        let mut messages = app_messages(&hub).into_iter();
        messages.find(|message| message["id"] == id).unwrap()
    };
    {
        let mut harness = harness.lock();
        harness.input_receipt =
            Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
        harness.prompts = vec![json!({"prompt":"p1","delivery":"waiting","cancellable":true})];
    }
    let waiting = send("waits");
    router.tick().unwrap();
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(shown(&waiting)["receipt"], "waiting");

    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true}));
    let sent = send("goes");
    hub.press(
        7,
        Some(id.into()),
        &waiting,
        vendetta_chat_router::CANCEL_WAITING,
        None,
        None,
    )
    .unwrap();
    {
        let agent = &mut harness.lock().agents[0];
        agent["project_id"] = json!("git:https://git.example.dev/a/api");
        agent["project_name"] = json!("api");
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_ne!(app_topic(&hub)["group"], group, "the chat moved");
    let harness = harness.lock();
    let texts: Vec<&Value> = harness
        .calls
        .iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| &args["text"])
        .collect();
    assert_eq!(texts, ["waits", "goes"]);
    let cancels = harness
        .calls
        .iter()
        .filter(|(name, args)| name == "cancel_prompt" && args["prompt"] == "p1");
    assert_eq!(cancels.count(), 1);
    drop(harness);
    assert_eq!(shown(&sent)["outcome"], "accepted");
    assert_eq!(shown(&waiting)["receipt"], "cancelled");
}

/// Row 43: what a group's member asks is told in the member's own chat, once.
#[test]
fn a_groups_member_that_asks_alerts_in_its_own_chat_once() {
    use crate::app::groups::Listed;
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let own = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let list = |waits_for: Value| {
        let group = json!({"id": "00000000000000a1", "title": "Shop", "created_ms": 1,
            "members": [{"no": 1, "name": "Ada", "agent": "conversation-a", "harness": "claude",
                "left": false, "busy": true, "waits_for": waits_for}],
            "asks": [{"row": 1, "from": 0, "member": 1, "state": "given"}]});
        let group = serde_json::from_value(group).unwrap();
        (hub.lock().groups_listed(Listed::owners(vec![group]))).unwrap();
    };
    list(Value::Null);
    harness.lock().agents[0]["state"] = json!("input");
    pending_question(&harness);
    list(json!("question"));
    router.tick().unwrap();
    list(json!("question"));
    router.tick().unwrap();

    let push = receiver.try_recv().expect("the question pushes");
    assert!(push.question, "{push:?}");
    assert_eq!(push.topic.as_deref(), Some(&*own));
    assert!(receiver.try_recv().is_err(), "once");
    let snapshot = hub.lock().snapshot_json();
    let topics = snapshot["topics"].as_array().unwrap();
    let group = topics.iter().find(|topic| topic["group_chat"].is_object());
    let group = group.unwrap();
    assert_eq!(group["state"], "question");
    assert_eq!(group["group_chat"]["members"][0]["topic"], own);
    let id = group["id"].as_str().unwrap();
    let state = hub.lock();
    assert!(
        state
            .messages
            .get(&Some(id.to_owned()))
            .is_none_or(|said| said.is_empty())
    );
}
