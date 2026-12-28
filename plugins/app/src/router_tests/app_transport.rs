//! Router integration through the native app transport.

use super::*;
use crate::app_devices::now_ms;

fn app_text(hub: &crate::app::Hub, topic: &str, text: &str) -> String {
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: format!("client-{text}"),
        device: None,
        topic: Some(topic.into()),
        text: Some(text.into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap()
}

fn app_press(hub: &crate::app::Hub, topic: &str, label: &str) -> bool {
    let target = app_messages(hub).into_iter().rev().find_map(|message| {
        let data = message["buttons"]
            .as_array()?
            .iter()
            .flat_map(|row| row.as_array().into_iter().flatten())
            .find(|button| button["text"] == label)?["data"]
            .as_str()?
            .to_owned();
        Some((message["id"].as_str()?.to_owned(), data))
    });
    let Some((message, data)) = target else {
        return false;
    };
    hub.press(7, Some(topic.into()), &message, &data, None, None)
        .unwrap();
    true
}

#[test]
fn app_topics_are_grouped_by_project_and_carry_agent_state() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub);
    assert_eq!(topic["title"], "Worker");
    assert_eq!(topic["state"], "idle");
    let snapshot = hub.lock().snapshot_json();
    assert_eq!(snapshot["groups"][0]["name"], "project");
    assert_eq!(topic["group"], snapshot["groups"][0]["id"]);

    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["state"], "running");
}

#[test]
fn app_owner_text_reaches_the_exact_agent_and_is_acknowledged() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let id = app_text(&hub, &topic, "hello from the app");
    router.tick().unwrap();
    let calls = harness.lock().calls.clone();
    let send = calls
        .iter()
        .find(|(name, _)| name == "send_message")
        .expect("send_message");
    assert_eq!(send.1["id"], "live-a");
    assert_eq!(send.1["text"], "hello from the app");
    let owner = app_messages(&hub)
        .into_iter()
        .find(|message| message["id"] == id)
        .unwrap();
    assert_eq!(owner["outcome"], "accepted");
    assert_eq!(owner["from"], "owner");
    // The consumed update is not handed out again.
    router.tick().unwrap();
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_message")
            .count(),
        1
    );
    assert!(hub.lock().incoming.is_empty());
}

/// The owner's message names its row in the message log before its agent has it, where the log is
/// told then, and says no more than the send's answer.
#[test]
fn the_owners_message_names_its_row_before_it_is_sent() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().agents[0]["provider"] = json!("claude");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let told = |id: &str| -> Vec<Value> {
        let state = hub.lock();
        let events = state.events_after(&state.epoch.clone(), 0).unwrap();
        events
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "edit" && event["message"]["id"] == id)
            .map(|event| json!([event["message"]["sources"], event["message"]["said"]]))
            .collect()
    };
    let named = |harness: &Arc<Mutex<Harness>>| {
        let request = harness.lock().sent_as.last().unwrap().clone();
        vendetta_protocol::given_source(&request)
    };
    // The answer's name need not be guessed from the test's: only its time is new.
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true,
        "row":{"source":"taken","ts_ms":42}}));
    let taken = app_text(&hub, &topic, "the log has this");
    router.tick().unwrap();
    let source = named(&harness);
    let told_of_it = told(&taken);
    assert_eq!(told_of_it[0], json!([[source], [0]]), "{told_of_it:?}");
    assert_eq!(told_of_it.last().unwrap(), &json!([["taken"], [42]]));

    // Its log took nothing: no row will come.
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true}));
    let bare = app_text(&hub, &topic, "the log has not");
    router.tick().unwrap();
    let source = named(&harness);
    assert_eq!(told(&bare)[0], json!([[source], [0]]));
    assert_eq!(told(&bare).last().unwrap(), &json!([null, null]));

    // A command is no message there, and no other harness tells the log beforehand.
    let command = app_text(&hub, &topic, "/compact");
    router.tick().unwrap();
    assert!(
        told(&command)
            .iter()
            .all(|edit| edit == &json!([null, null]))
    );

    // One saved before its agent gets it is there under its own id, a command too.
    harness.lock().agents[0]["saves_messages"] = json!(true);
    harness.lock().input_receipt = None;
    let saved = app_text(&hub, &topic, "/compact");
    let before = harness.lock().sent_as.len();
    let end = Instant::now() + Duration::from_secs(20);
    while harness.lock().sent_as.len() == before {
        assert!(Instant::now() < end);
        router.tick().unwrap();
    }
    let request = harness.lock().sent_as.last().unwrap().clone();
    assert_eq!(told(&saved)[0], json!([[request], [0]]));
}

#[test]
fn app_owner_prompts_read_waiting_then_read_or_dropped_or_unknown() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let receipt = |message: &str| {
        app_messages(&hub)
            .into_iter()
            .find(|owner| owner["id"] == message)
            .unwrap()["receipt"]
            .clone()
    };
    let mut sent = Vec::new();
    for (prompt, text) in [("p1", "read me"), ("p2", "drop me"), ("p3", "forget me")] {
        {
            // The worker lists each prompt it accepted.
            let mut harness = harness.lock();
            harness.input_receipt =
                Some(json!({"id":"live-a","submitted":true,"prompt":prompt,"delivery":"waiting"}));
            harness
                .prompts
                .push(json!({"prompt":prompt,"delivery":"waiting"}));
        }
        let id = app_text(&hub, &topic, text);
        router.tick().unwrap();
        assert_eq!(receipt(&id), "waiting");
        sent.push(id);
    }
    // Read while idle: no receipt to follow.
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p4","delivery":"read"}));
    let idle = app_text(&hub, &topic, "read at once");
    router.tick().unwrap();
    assert_eq!(receipt(&idle), "read");
    // An untracked prompt carries none.
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true}));
    let untracked = app_text(&hub, &topic, "untracked");
    router.tick().unwrap();
    assert_eq!(receipt(&untracked), Value::Null);
    let edits = || {
        let state = hub.lock();
        state
            .events_after(&state.epoch.clone(), 0)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "edit" && event["message"]["receipt"] != Value::Null)
            .count()
    };
    let before = edits();
    // The worker restarted and forgot p3.
    harness.lock().prompts = vec![
        json!({"prompt":"p1","delivery":"read"}),
        json!({"prompt":"p2","delivery":"dropped"}),
    ];
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(receipt(&sent[0]), "read");
    assert_eq!(receipt(&sent[1]), "dropped");
    assert_eq!(receipt(&sent[2]), Value::Null);
    assert_eq!(edits(), before + 2);
    // The app marks it on the message itself: no notice in the chat.
    assert!(
        !app_messages(&hub)
            .iter()
            .any(|message| message["text"] == vendetta_chat_router::router::receipts::DROPPED)
    );
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(edits(), before + 2, "Each change is shown once");
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_message")
            .count(),
        5
    );
}

#[test]
fn app_finals_render_as_markdown_messages() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "next",
            &[("m1", "**Done** with `code`\n\n```rust\nfn main() {}\n```")],
            false,
        ),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let finals: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["format"] == "markdown")
        .collect();
    assert_eq!(finals.len(), 1, "{:?}", app_messages(&hub));
    assert!(finals[0]["text"].as_str().unwrap().contains("```rust"));
    assert_eq!(finals[0]["from"], "agent");
}

#[test]
fn app_questions_use_native_buttons_and_answer_exactly() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    pending_question(&harness);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["state"], "question");
    // The menu also arrives as a card whose choices are the same buttons.
    let menu = app_messages(&hub)
        .into_iter()
        .find(|message| message.get("question").is_some())
        .expect("question card");
    let card = &menu["question"];
    assert_eq!(
        (card["step"].clone(), card["steps"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(card["options"][0]["number"], 1);
    assert_eq!(card["options"][0]["data"], menu["buttons"][0][0]["data"]);
    let cancel = card["actions"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (cancel["text"].clone(), cancel["role"].clone()),
        (json!("Cancel"), json!("cancel"))
    );
    assert!(!card["prompt"].as_str().unwrap().is_empty());
    assert!(app_press(&hub, &topic, "1"), "{:?}", app_messages(&hub));
    router.tick().unwrap();
    // Single-question menus may offer a review step before submitting.
    for label in ["Submit", "Send", "Done"] {
        if harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "answer_agent_question")
        {
            break;
        }
        if app_press(&hub, &topic, label) {
            router.tick().unwrap();
        }
    }
    let calls = harness.lock().calls.clone();
    let answer = calls
        .iter()
        .find(|(name, _)| name == "answer_agent_question")
        .unwrap_or_else(|| panic!("{:?}", app_messages(&hub)));
    assert_eq!(answer.1["id"], "live-a");
    assert_eq!(answer.1["question_id"], "0123456789abcdef0123456789abcdef");
    // Stale buttons are gone and an answer receipt follows.
    router.tick().unwrap();
    assert!(!app_press(&hub, &topic, "1"));
    let messages = app_messages(&hub);
    // The menus stay cards, resolved, never a wall of their text.
    let menus: Vec<&Value> = messages
        .iter()
        .filter(|message| message.get("question").is_some())
        .collect();
    assert!(!menus.is_empty());
    assert!(
        menus
            .iter()
            .all(|menu| menu["question"]["resolved"] == true && menu.get("buttons").is_none())
    );
    // The receipt carries the answer the agent took, as a card's data.
    let receipt = messages
        .iter()
        .find(|message| message.get("answered").is_some())
        .unwrap_or_else(|| panic!("{messages:?}"));
    assert!(
        receipt["text"]
            .as_str()
            .unwrap()
            .starts_with("Question answered.")
    );
    let answered = &receipt["answered"];
    assert_eq!(answered["cancelled"], false);
    let item = &answered["items"][0];
    assert!(!item["question"].as_str().unwrap().is_empty());
    assert_eq!(
        item["choices"].as_array().map(Vec::len),
        Some(1),
        "{answered}"
    );
}

#[test]
fn app_approvals_the_owner_cannot_answer_surface_without_buttons() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("approval");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["state"], "approval");
    let notice = receiver.try_recv().expect("approval push");
    assert!(notice.body.contains("Approval required"), "{notice:?}");
    for message in app_messages(&hub) {
        assert!(message.get("buttons").is_none(), "{message}");
    }
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name.contains("approve"))
    );
}

#[test]
fn a_multi_question_menu_turns_its_page_in_place() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    {
        let mut harness = harness.lock();
        harness.agents[0]["question_pending"] = json!(true);
        harness.questions.insert(
            "live-a".into(),
            json!({
                "id": "0123456789abcdef0123456789abcdef",
                "questions": [
                    {"id": "0", "header": "Target", "question": "Where first?",
                        "options": [{"label": "Staging"}, {"label": "Production"}], "custom": true},
                    {"id": "1", "header": "When", "question": "Since when?",
                        "options": [{"label": "Today"}, {"label": "Last week"}], "custom": true},
                ],
            }),
        );
    }
    router.tick().unwrap();
    let live = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message.get("question").is_some() && message.get("buttons").is_some())
            .collect()
    };
    let first = live(&hub);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["question"]["step"], 1);
    assert!(app_press(&hub, &topic, "1"), "{:?}", app_messages(&hub));
    router.tick().unwrap();
    // The same message now shows the second page; no older page stays live.
    let after = live(&hub);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0]["id"], first[0]["id"]);
    assert_eq!(after[0]["question"]["step"], 2);
    assert_eq!(
        app_messages(&hub)
            .iter()
            .filter(|message| message.get("question").is_some())
            .count(),
        1
    );
}

#[test]
fn an_answerable_permission_dialog_shows_allow_and_deny_in_the_app() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("approval");
        harness.approvals = vec![json!({"id": "a".repeat(32), "tool": "Bash",
            "input": {"command": "rm -f /tmp/scratch/archive.zip"},
            "full": {"command": "rm -f /tmp/scratch/archive.zip"}, "whole": true, "reason": null,
            "call": "k0123456789ab"})];
    }
    router.tick().unwrap();
    let messages = app_messages(&hub);
    let menu = messages
        .iter()
        .find(|message| message.get("buttons").is_some())
        .expect("an approval menu");
    // Beside the card, which older apps read whole or not at all.
    assert_eq!(menu["call"], "k0123456789ab");
    assert!(
        menu["text"]
            .as_str()
            .unwrap()
            .contains("Bash: rm -f /tmp/scratch/archive.zip")
    );
    let buttons = &menu["buttons"][0];
    assert_eq!(buttons[0]["text"], "Allow once");
    assert!(buttons[0].get("role").is_none());
    assert_eq!(buttons[1]["text"], "Deny");
    assert_eq!(buttons[1]["role"], "cancel");
    assert_eq!(
        menu["approval"],
        json!({"tool": "Bash", "code": "rm -f /tmp/scratch/archive.zip",
               "answerable": {"by": "now"}})
    );
    assert!(!messages.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("approve only in its provider terminal"))
    }));
}

#[test]
fn each_open_approvals_card_comes_back_after_the_app_restarts_and_is_answered_there() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("approval");
        harness.approvals = vec![
            json!({"id": "a".repeat(32), "tool": "Bash",
                "input": {"command": "mkdir -p exp"}, "full": {"command": "mkdir -p exp"},
                "whole": true, "reason": null}),
            json!({"id": "b".repeat(32), "tool": "Bash", "input": {"command": "make"},
                "full": {"command": "make"}, "whole": true, "reason": null, "agent": "Review"}),
        ];
    }
    router.tick().unwrap();
    let cards = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message.get("approval").is_some())
            .collect()
    };
    assert_eq!(cards(&hub).len(), 2);
    drop(router);
    // The plugin restarts: its chats' messages are gone, the dialog is still open.
    let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let mut router = open_with(
        directory.path().join(super::ROUTER_STATE),
        harness.clone(),
        false,
        stop.clone(),
        Box::new(crate::app::App::with_hub(hub.clone(), stop)),
    );
    router.tick().unwrap();
    router.tick().unwrap();
    let shown = cards(&hub);
    assert_eq!(shown.len(), 2, "{:?}", app_messages(&hub));
    for (card, code) in shown.iter().zip(["mkdir -p exp", "make"]) {
        assert_eq!(card["approval"]["code"], code);
        assert_eq!(card["approval"]["answerable"]["by"], "now");
    }
    assert_eq!(app_topic(&hub)["state"], "approval");
    assert!(app_press(&hub, &topic, "Allow once"));
    router.tick().unwrap();
    let shown = cards(&hub);
    assert_eq!(shown[1]["approval"]["decision"], "allowed");
    assert!(shown[0]["approval"].get("decision").is_none());
}

/// On a worker's own app, a question and an approval of another worker's agent
/// are answered in its chat, naming that agent.
#[test]
fn another_workers_question_and_approval_are_answered_on_a_workers_own_app() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (desk, vm) = ("00112233aabbccdd", "8899aabbccddeeff");
    {
        let mut harness = harness.lock();
        let agent = &mut harness.agents[0];
        agent["id"] = json!("live-a");
        for (field, inner) in [
            (
                "process_key",
                vendetta_protocol::process_key("boot", "claude", 7, "11"),
            ),
            (
                "conversation_key",
                vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session-a"),
            ),
        ] {
            agent[field] = json!(vendetta_protocol::worker_key(vm, &inner).unwrap());
        }
        agent["worker"] = json!({"id": vm, "name": "vm"});
    }
    hub.lock().set_worker_id(Some(desk.into()));
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    assert!(hub.lock().elsewhere(&topic));
    pending_question(&harness);
    router.tick().unwrap();
    for label in ["1", "Submit", "Send", "Done"] {
        if app_press(&hub, &topic, label) {
            router.tick().unwrap();
        }
    }
    let called = |method: &str| -> Vec<Value> {
        let harness = harness.lock();
        let calls = harness.calls.iter().filter(|(name, _)| name == method);
        calls.map(|(_, params)| params.clone()).collect()
    };
    let answered = called("answer_agent_question");
    assert_eq!(answered.len(), 1, "{:?}", app_messages(&hub));
    assert_eq!(answered[0]["id"], "live-a");
    {
        let mut harness = harness.lock();
        harness.questions.clear();
        harness.agents[0]["question_pending"] = json!(false);
        harness.agents[0]["state"] = json!("approval");
        harness.approvals = vec![json!({"id": "a".repeat(32), "tool": "Bash",
            "input": {"command": "make"}, "full": {"command": "make"}, "whole": true, "reason": null})];
    }
    router.tick().unwrap();
    assert!(
        app_press(&hub, &topic, "Allow once"),
        "{:?}",
        app_messages(&hub)
    );
    router.tick().unwrap();
    let allowed = called("answer_agent_approval");
    assert_eq!(allowed.len(), 1, "{:?}", app_messages(&hub));
    assert_eq!(allowed[0]["id"], "live-a");
    assert_eq!(allowed[0]["approval_id"], "a".repeat(32));
}

/// A chat of a run's agent takes a message. One sent again waits while the run can't be reached,
/// and once its worker left the fleet it reaches no agent and says why.
#[test]
fn a_message_to_a_run_that_ended_goes_nowhere_and_says_so() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let run = "8899aabbccddeeff";
    let worker = |state: &str| json!({"id": run, "name": "github-fix", "state": state});
    {
        let mut h = harness.lock();
        for (field, inner) in [
            (
                "process_key",
                vendetta_protocol::process_key("boot", "claude", 7, "11"),
            ),
            (
                "conversation_key",
                vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session-a"),
            ),
        ] {
            h.agents[0][field] = json!(vendetta_protocol::worker_key(run, &inner).unwrap());
        }
        h.agents[0]["worker"] = json!({"id": run, "name": "github-fix"});
        h.workers = Some(json!({"workers": [worker("linked")]}));
    }
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let sent = || {
        let harness = harness.lock();
        let calls = harness.calls.iter();
        calls.filter(|(name, _)| name == "send_message").count()
    };
    app_text(&hub, &topic, "to the run");
    router.tick().unwrap();
    assert_eq!(sent(), 1);
    let mut until = |workers: Value, field: &str, value: &str| {
        harness.lock().agents.clear();
        harness.lock().workers = Some(json!({ "workers": workers }));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            router.tick().unwrap();
            let said = app_messages(&hub).pop().unwrap();
            if said["text"] == "again" && said[field] == value {
                return said["reason"].as_str().unwrap().to_owned();
            }
            assert!(std::time::Instant::now() < end, "{said}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    app_text(&hub, &topic, "again");
    let away = until(json!([worker("unreachable")]), "receipt", "waiting");
    assert!(
        away.contains("github-fix, which can't be reached"),
        "{away}"
    );
    let ended = until(json!([]), "outcome", "rejected");
    assert!(ended.contains("conversation is gone"), "{ended}");
    assert_eq!(sent(), 1);
}

/// The coordinator is back before a chat's computer: what was written meanwhile waits, the first
/// as the others, and goes once and in order when that computer lists its agent.
#[test]
fn messages_wait_for_a_computer_that_is_back_after_the_coordinator() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let desk = "8899aabbccddeeff";
    let worker = |state: &str| json!({"workers": [{"id": desk, "name": "desk", "state": state}]});
    {
        let mut h = harness.lock();
        let (boot, provider) = ("boot", "claude");
        let process = vendetta_protocol::process_key(boot, provider, 7, "11");
        let key = vendetta_protocol::conversation_key(boot, provider, 7, "11", "session-a");
        for (field, inner) in [("process_key", process), ("conversation_key", key)] {
            h.agents[0][field] = json!(vendetta_protocol::worker_key(desk, &inner).unwrap());
        }
        h.agents[0]["worker"] = json!({"id": desk, "name": "desk"});
        h.workers = Some(worker("linked"));
    }
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let sent = || {
        let harness = harness.lock();
        let calls = harness
            .calls
            .iter()
            .filter(|(name, _)| name == "send_message");
        let texts = calls.map(|(_, args)| args["text"].as_str().unwrap().to_owned());
        texts.collect::<Vec<_>>()
    };
    harness.lock().partial_listing = true;
    harness.lock().workers = Some(worker("unreachable"));
    for text in ["first", "second"] {
        app_text(&hub, &topic, text);
        let _ = router.tick();
    }
    assert!(sent().is_empty());
    for message in app_messages(&hub) {
        assert_eq!(message["receipt"], "waiting", "{message}");
        assert!(message["outcome"].is_null(), "{message}");
    }
    harness.lock().partial_listing = false;
    harness.lock().workers = Some(worker("linked"));
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let sent = sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[0].contains("first") && sent[1].contains("second"),
        "{sent:?}"
    );
}

/// Each open dialog has its card: a subagent's says who asks, and is answered as the agent's own.
/// One only the terminal answers offers no buttons until it can be answered here.
#[test]
fn a_subagents_permission_dialog_is_answered_beside_one_of_the_terminals() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("approval");
        harness.approvals = vec![
            json!({"id": "a".repeat(32), "tool": "Bash",
            "input": {"command": "mkdir -p exp"}, "full": {"command": "mkdir -p exp\nls"},
            "whole": true, "reason": null, "agent": "Adversarial review"}),
            json!({"id": "b".repeat(32), "tool": "Bash", "input": {"command": "make"},
                "full": {"command": "make"}, "whole": true, "reason": null, "terminal": true}),
        ];
    }
    router.tick().unwrap();
    router.tick().unwrap();
    let cards = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message.get("approval").is_some())
            .collect()
    };
    let shown = cards(&hub);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[0]["buttons"][0][0]["text"], "Allow once");
    assert_eq!(
        shown[0]["approval"],
        json!({"tool": "Bash", "code": "mkdir -p exp\nls",
               "agent": "Adversarial review", "answerable": {"by": "now"}})
    );
    assert!(shown[1].get("buttons").is_none());
    assert_eq!(
        shown[1]["approval"],
        json!({"tool": "Bash", "code": "make", "terminal": true})
    );
    // Answerable here now, then not: the same card gains and loses its buttons, its notice stays.
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    for terminal in [false, true] {
        harness.lock().approvals[1]["terminal"] = json!(terminal);
        router.tick().unwrap();
        let shown = cards(&hub);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[1].get("buttons").is_none(), terminal);
    }
    assert!(
        receiver.try_iter().all(|notice| notice.clear.is_empty()),
        "still waiting"
    );
    // The subagent's alone is answered.
    assert!(app_press(&hub, &topic, "Deny"));
    router.tick().unwrap();
    let shown = cards(&hub);
    assert_eq!(shown[0]["approval"]["decision"], "denied");
    assert!(shown[1]["approval"].get("decision").is_none());
}

#[test]
fn an_edit_approval_is_a_card_that_says_how_it_ended_in_place() {
    for (label, decision) in [("Allow once", "allowed"), ("Deny", "denied")] {
        let (_directory, harness, hub, mut router) = app_fixture("idle");
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        {
            let mut harness = harness.lock();
            harness.agents[0]["state"] = json!("approval");
            harness.approvals = vec![json!({"id": "a".repeat(32), "tool": "Edit",
                "input": {"file_path": "/src/a.rs", "old_string": "let a = 1;", "new_string": "let a = 2;"},
                "full": {"file_path": "/src/a.rs", "old_string": "let a = 1;\nlet b = 1;",
                    "new_string": "let a = 2;\nlet b = 1;"},
                "whole": true, "reason": "Edits need approval"})];
        }
        router.tick().unwrap();
        let card = app_messages(&hub)
            .into_iter()
            .find(|message| message.get("approval").is_some())
            .expect("an approval card");
        assert_eq!(
            card["approval"],
            json!({"tool": "Edit", "path": "/src/a.rs",
                   "old": "let a = 1;\nlet b = 1;", "new": "let a = 2;\nlet b = 1;",
                   "reason": "Edits need approval", "answerable": {"by": "now"}})
        );
        assert!(app_press(&hub, &topic, label));
        router.tick().unwrap();
        let messages = app_messages(&hub);
        let settled = messages
            .iter()
            .find(|message| message["id"] == card["id"])
            .unwrap();
        assert_eq!(settled["approval"]["decision"], decision, "{settled}");
        assert!(settled.get("buttons").is_none());
        assert_eq!(settled["approval"]["path"], "/src/a.rs");
        // No sentence repeats what the card says.
        assert!(
            !messages.iter().any(|message| message["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("You "))),
            "{messages:?}"
        );
    }
}

#[test]
fn app_pushes_are_suppressed_while_the_topic_is_open() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    hub.lock().set_foreground(1, true, Some(topic));
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "visible reply")], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "visible reply")
    );
    assert!(receiver.try_recv().is_err());
}

#[test]
fn app_voice_notes_show_their_transcription() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.tick().unwrap();
    router.transcriber = Some(std::sync::Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: "spoken app prompt".into(),
    }));
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let wav = STANDARD
        .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
        .unwrap();
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "voice".into(),
        device: None,
        topic: Some(topic),
        text: None,
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: vec![crate::app::Attachment {
            kind: crate::app::AttachmentKind::Voice,
            mime: "audio/wav".into(),
            bytes: wav,
            file_name: None,
            duration: Some(1),
            marks: Vec::new(),
            video: None,
        }],
        marks: Vec::new(),
    })
    .unwrap();
    for _ in 0..4 {
        router.tick().unwrap();
        if harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "send_message")
        {
            break;
        }
    }
    let calls = harness.lock().calls.clone();
    let send = calls
        .iter()
        .find(|(name, _)| name == "send_message")
        .unwrap_or_else(|| panic!("{:?}", app_messages(&hub)));
    assert!(
        send.1["text"]
            .as_str()
            .unwrap()
            .contains("spoken app prompt")
    );
    router.tick().unwrap();
    // The transcription shows on the voice note itself, not as a separate echo.
    let messages = app_messages(&hub);
    let voice = messages
        .iter()
        .find(|message| message["kind"] == "voice")
        .unwrap();
    assert_eq!(voice["transcript"], "spoken app prompt");
    assert!(
        !messages.iter().any(|message| message["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Voice message sent"))),
        "{messages:?}"
    );
}

#[test]
fn app_photos_reach_native_image_providers() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().native_images.insert("live-a".into());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 0, 0, 255]).unwrap();
    }
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "photo".into(),
        device: None,
        topic: Some(topic),
        text: Some("what is this?".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: vec![crate::app::Attachment {
            kind: crate::app::AttachmentKind::Photo,
            mime: "image/png".into(),
            bytes: png.clone(),
            file_name: None,
            duration: None,
            marks: Vec::new(),
            video: None,
        }],
        marks: Vec::new(),
    })
    .unwrap();
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let calls = harness.lock().calls.clone();
    let send = calls
        .iter()
        .find(|(name, _)| name == "send_image")
        .unwrap_or_else(|| panic!("{:?} {:?}", calls, app_messages(&hub)));
    assert_eq!(send.1["text"], "what is this?");
    assert_eq!(
        STANDARD
            .decode(send.1["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        png
    );
}

#[test]
fn app_uploaded_videos_and_large_documents_reach_the_agent_as_private_files() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let video = fs::read(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    // Past the 20 MiB an inline document may be.
    let large: Vec<u8> = (0..21 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let mut uploads = crate::app_upload::Uploads::open(directory.path().join("uploads")).unwrap();
    let mut attachments = Vec::new();
    for (id, kind, mime, name, bytes) in [
        (
            "v",
            crate::app_wire::UploadKind::Video,
            "video/mp4",
            "clip.mp4",
            &video,
        ),
        (
            "d",
            crate::app_wire::UploadKind::Document,
            "application/zip",
            "logs.zip",
            &large,
        ),
    ] {
        uploads
            .start(
                "dev",
                crate::app_wire::UploadStart {
                    upload: id.into(),
                    kind,
                    mime: mime.into(),
                    size: bytes.len() as u32,
                    file_name: Some(name.into()),
                },
            )
            .unwrap();
        let mut offset = 0;
        for piece in bytes.chunks(crate::app_upload::CHUNK as usize) {
            offset = uploads.chunk("dev", offset, id, piece).unwrap().received;
        }
        let checked = uploads.checked("dev", id).unwrap();
        let staged = crate::media_store::Store::stage_upload(
            hub.media().directory(),
            &checked.path,
            &checked.sha,
            &checked.meta,
        )
        .unwrap();
        attachments.push(crate::app::Attachment {
            kind: if checked.video {
                crate::app::AttachmentKind::Video
            } else {
                crate::app::AttachmentKind::Document
            },
            mime: checked.meta.mime.clone(),
            bytes: Vec::new(),
            file_name: checked.meta.name.clone(),
            duration: None,
            marks: Vec::new(),
            video: Some(staged),
        });
    }
    let id = hub
        .submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "files".into(),
            device: None,
            topic: Some(topic.clone()),
            text: Some("look at these".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments,
            marks: Vec::new(),
        })
        .unwrap();
    // Uploads go once sent: the kept copies are the message's.
    uploads.cancel("dev", "v");
    uploads.cancel("dev", "d");
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let calls = harness.lock().calls.clone();
    let send = calls
        .iter()
        .find(|(name, _)| name == "send_message")
        .unwrap_or_else(|| panic!("{:?} {:?}", calls, app_messages(&hub)));
    let prompt = send.1["text"].as_str().unwrap();
    assert!(
        prompt.starts_with("Current video:\nOriginal filename (quoted): \"clip.mp4\""),
        "{prompt}"
    );
    assert!(
        prompt.contains("Current document:\nOriginal filename (quoted): \"logs.zip\""),
        "{prompt}"
    );
    assert!(
        prompt.trim_end().ends_with("Album member 1 caption (quoted): \"look at these\"\nAlbum member 2 caption (quoted): \"\""),
        "{prompt}"
    );
    let paths: Vec<PathBuf> = prompt
        .lines()
        .filter_map(|line| line.strip_prefix("Private local path (quoted): "))
        .map(|path| serde_json::from_str(path).unwrap())
        .collect();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].to_string_lossy().ends_with(".mp4"), "{paths:?}");
    assert_eq!(fs::read(&paths[0]).unwrap(), video);
    assert!(paths[1].to_string_lossy().ends_with(".zip"), "{paths:?}");
    assert_eq!(fs::read(&paths[1]).unwrap(), large);
    // The chat shows a playable video and a file, both kept copies.
    let owner = app_messages(&hub)
        .into_iter()
        .find(|message| message["id"] == id)
        .unwrap();
    assert_eq!(owner["kind"], "album", "{owner}");
    assert_eq!(owner["outcome"], "accepted", "{owner}");
    let blobs = owner["blobs"].as_array().unwrap();
    assert_eq!(blobs[0]["mime"], "video/mp4");
    assert!(blobs[0]["duration_ms"].as_u64().unwrap() > 0, "{owner}");
    assert!(blobs[0]["width"].as_u64().unwrap() > 0, "{owner}");
    assert_eq!(blobs[1]["mime"], "application/zip");
    assert_eq!(blobs[1]["size"], large.len());
    assert!(blobs[1].get("width").is_none(), "{owner}");
    for blob in blobs {
        let id = blob["id"].as_str().unwrap();
        assert!(crate::media_store::is_pinned(id), "{blob}");
        assert!(hub.media().shown_in(id, Some(&topic)));
    }
}

#[test]
fn app_root_commands_reply_in_the_root_chat() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Arc::new(Mutex::new(Harness {
        agents: vec![agent("idle")],
        ..Harness::default()
    }));
    let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let transport = Box::new(crate::app::App::with_hub(hub.clone(), stop.clone()));
    let mut router = open_with(
        directory.path().join(super::ROUTER_STATE),
        harness.clone(),
        true,
        stop,
        transport,
    );
    router.tick().unwrap();
    for text in ["/help extra", "/help", "/agents", "hello master"] {
        hub.submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: text.into(),
            device: None,
            topic: None,
            text: Some(text.into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap();
        router.tick().unwrap();
    }
    let replies: Vec<String> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["topic"].is_null() && message["from"] == "agent")
        .map(|message| message["text"].as_str().unwrap().to_owned())
        .collect();
    // Commands answer in the chat, a mistyped one too; a refused message
    // carries why on itself.
    assert_eq!(replies.len(), 3, "{replies:?}");
    assert_eq!(replies[0], "Use /help. Nothing was sent.");
    assert!(replies[1].starts_with("Agent messaging commands:"));
    assert!(replies[2].starts_with("Live agents") && replies[2].contains("project / Worker"));
    let refused = |text: &str| {
        app_messages(&hub)
            .into_iter()
            .find(|message| message["from"] == "owner" && message["text"] == text)
            .unwrap()
    };
    let master = refused("hello master");
    assert_eq!(master["outcome"], "rejected");
    assert!(
        master["reason"]
            .as_str()
            .unwrap()
            .starts_with("No unique Master is configured and live.")
    );
    assert!(refused("/help")["reason"].is_null());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "send_message")
    );
}

#[test]
fn app_topics_show_transcript_history_once_per_process() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().transcript_history = vec![
        json!({"owner":true,"text":"Fix the race","ts_ms":1_700_000_000_000_i64,"key":7}),
        json!({"owner":false,"text":"Weighing the lock order","ts_ms":1_700_000_001_000_i64,
            "key":507,"response":true,"thinking":true}),
        json!({"owner":false,"text":"Fixed **it**","ts_ms":1_700_000_001_000_i64,"key":508}),
    ];
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().history_reads, 1);
    // The app always reads thinking with history.
    let reads: Vec<_> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "read_agent_history")
        .map(|(_, args)| args.clone())
        .collect();
    assert_eq!(
        reads,
        [json!({"id":"live-a","responses":true,"reasoning":true})]
    );
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let history: Vec<_> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["history"] == true)
        .collect();
    assert_eq!(history.len(), 3, "{history:?}");
    assert_eq!(history[0]["id"], "1700000000000507");
    assert_eq!(history[0]["from"], "owner");
    assert_eq!(history[0]["format"], "plain");
    // A record's thinking sorts before its text.
    assert_eq!(history[1]["id"], "1700000001000507");
    assert_eq!(history[1]["format"], "progress");
    assert_eq!(history[1]["responses"], json!(["Weighing the lock order"]));
    assert_eq!(history[1]["thinking"], json!([0]));
    assert_eq!(history[2]["id"], "1700000001000508");
    assert_eq!(history[2]["from"], "agent");
    assert_eq!(history[2]["text"], "Fixed **it**");
    assert_eq!(history[2]["format"], "markdown");
    assert!(history[2].get("thinking").is_none());
    assert!(
        history
            .iter()
            .all(|message| message["topic"] == topic.as_str())
    );
    assert!(files_containing(directory.path(), "lock order").is_empty());
}

fn prompt_reads(harness: &Arc<Mutex<Harness>>) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, args)| {
            name == "read_agent_history" && *args == json!({"id":"live-a","limit":6})
        })
        .count()
}

#[test]
fn app_chats_show_a_prompt_sent_elsewhere_once_its_turn_is_seen() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    // The chat opens before the agent's transcript holds the Master's prompt.
    router.tick().unwrap();
    assert!(app_messages(&hub).is_empty());
    harness.lock().transcript_history = vec![
        json!({"owner":false,"text":"An earlier reply","ts_ms":1_699_999_000_000_i64,"key":9}),
        json!({"owner":true,"text":"Task from the owner: map the data","ts_ms":1_700_000_000_000_i64,"key":7}),
    ];
    commentary(&harness, "turn-1", "Looking at the data");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Still looking");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    // Read once for the turn, not on every update.
    assert_eq!(prompt_reads(&harness), 1);
    let messages = app_messages(&hub);
    let shown: Vec<_> = messages
        .iter()
        .filter(|message| message["history"] == true)
        .collect();
    assert_eq!(shown.len(), 1, "{messages:?}");
    assert_eq!(shown[0]["from"], "owner");
    assert_eq!(shown[0]["text"], "Task from the owner: map the data");
    // Above the turn it started.
    assert_eq!(messages[0]["id"], shown[0]["id"]);
    assert_eq!(messages[1]["format"], "progress");
}

#[test]
fn app_chats_show_the_prompt_of_a_turn_too_short_to_be_seen_running() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    app_text(&hub, &topic, "hello from the app");
    router.tick().unwrap();
    harness.lock().transcript_history = vec![
        json!({"owner":true,"text":"hello from the app","ts_ms":now_ms(),"key":7}),
        json!({"owner":true,"text":"Typed in the terminal","ts_ms":now_ms() + 2_000,"key":8}),
    ];
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Done")], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(prompt_reads(&harness), 1);
    let mut owner: Vec<_> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .map(|message| (message["text"].clone(), message["history"] == true))
        .collect();
    owner.sort_by_key(|(text, _)| text.to_string());
    // What the chat sent shows once, as it sent it.
    assert_eq!(
        owner,
        [
            (json!("Typed in the terminal"), true),
            (json!("hello from the app"), false)
        ]
    );
}

#[test]
fn prompts_others_sent_in_the_owners_place_say_who_sent_them_with_working_links() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let mut member = agent("idle");
    member["id"] = json!("live-b");
    member["conversation_key"] = json!("conversation-b");
    member["process_key"] = json!("process-b");
    member["session_id"] = json!("session-b");
    member["title"] = json!("Member");
    harness.lock().agents.push(member);
    router.tick().unwrap();
    let topics = hub.lock().snapshot_json()["topics"].clone();
    let chat = |title: &str| {
        topics
            .as_array()
            .unwrap()
            .iter()
            .find(|topic| topic["title"] == title)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (lead, member) = (chat("Worker"), chat("Member"));
    let link = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-b"),
        None,
    );
    let update = format!("Vendetta team update\n\n- [Member finished]({link})");
    let hash = vendetta_protocol::reference::prompt_hash;
    {
        let mut h = harness.lock();
        h.transcript_history = vec![
            json!({"owner":true,"text":update,"ts_ms":1_700_000_000_000_i64,"key":7}),
            json!({"owner":true,"text":"Review the diff","ts_ms":1_700_000_001_000_i64,"key":8}),
            json!({"owner":true,"text":"Typed in the terminal","ts_ms":1_700_000_002_000_i64,"key":9}),
        ];
        // The newest first, as the worker lists them; untracked ones have no delivery.
        h.prompts = vec![
            json!({"prompt":"p3","conversation_key":"conversation-a","changed_ms":3,
                "origin":{"kind":"agent","conversation_key":"conversation-b","name":"✳ Member"},
                "text_hash":hash("Review the diff")}),
            json!({"prompt":"p2","conversation_key":"conversation-a","changed_ms":2,
                "origin":{"kind":"worker","name":"Team update"},"text_hash":hash(&update),
                "delivery":"read"}),
            // Another chat's prompt with the same words is not this one.
            json!({"prompt":"p1","conversation_key":"conversation-b","changed_ms":1,
                "origin":{"kind":"schedule","name":"daily"},"text_hash":hash("Typed in the terminal")}),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Done")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let shown: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner" && message["topic"] == lead.as_str())
        .collect();
    let by_text = |text: &str| {
        shown
            .iter()
            .find(|message| message["text"] == text)
            .unwrap_or_else(|| panic!("{text}: {shown:?}"))
            .clone()
    };
    let notice = by_text(&update);
    assert_eq!(
        notice["origin"],
        json!({"kind":"worker","name":"Team update"})
    );
    assert_eq!(notice["format"], "markdown");
    assert_eq!(
        notice["refs"],
        json!([{"link":link,"topic":member}]),
        "its link opens the member's chat"
    );
    let sent = by_text("Review the diff");
    assert_eq!(
        sent["origin"],
        json!({"kind":"agent","name":"Member","topic":member})
    );
    let typed = by_text("Typed in the terminal");
    assert!(typed.get("origin").is_none(), "{typed}");
    assert_eq!(typed["format"], "plain");
}

#[test]
fn a_team_update_the_worker_no_longer_lists_keeps_the_origin_its_history_names() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let update = "Vendetta team update: your muted members' events\n\n- \"web\" finished.";
    {
        let mut h = harness.lock();
        // A restarted worker lists no prompts; its history names the update.
        h.transcript_history = vec![
            json!({"owner":true,"text":update,"ts_ms":1_700_000_000_000_i64,"key":7,
                "origin":{"kind":"worker","name":"Team update"}}),
            json!({"owner":true,"text":"Typed","ts_ms":1_700_000_001_000_i64,"key":8}),
        ];
        h.prompts = Vec::new();
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Done")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let shown: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .collect();
    let by_text = |text: &str| {
        shown
            .iter()
            .find(|message| message["text"] == text)
            .unwrap_or_else(|| panic!("{text}: {shown:?}"))
            .clone()
    };
    let notice = by_text(update);
    assert_eq!(
        notice["origin"],
        json!({"kind":"worker","name":"Team update"})
    );
    assert_eq!(notice["format"], "markdown");
    assert!(by_text("Typed").get("origin").is_none());
}

/// The owner's messages in the chat, as their texts.
fn app_owner_texts(hub: &crate::app::Hub) -> Vec<String> {
    app_messages(hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .map(|message| message["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn app_chats_keep_messages_a_turn_joined_as_they_were_sent() {
    // Claude's Mod submits the prompts it held as one, a blank line between
    // them. The worker may no longer list them, or be another one.
    let two: &[&str] = &["Forgejo should have them", "Or proton pass"];
    let three: &[&str] = &["First\n\nwith a second paragraph", "Second", "Third"];
    for (sent, listed) in [(two, true), (three, true), (two, false), (three, false)] {
        let (_directory, harness, hub, mut router) = app_fixture("running");
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        for text in sent {
            app_text(&hub, &topic, text);
            router.tick().unwrap();
        }
        let prompts: Vec<String> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_message")
            .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(prompts.len(), sent.len(), "{prompts:?}");
        {
            let mut h = harness.lock();
            h.prompts = prompts
                .iter()
                .filter(|_| listed)
                .enumerate()
                .map(|(index, text)| {
                    json!({"prompt":format!("p{index}"),"conversation_key":"conversation-a",
                        "delivery":"read",
                        "text_hash":vendetta_protocol::reference::prompt_hash(text)})
                })
                .collect();
            h.transcript_history = vec![json!({"owner":true,"text":prompts.join("\n\n"),
                "ts_ms":now_ms(),"key":7})];
        }
        commentary(&harness, "turn-1", "On it");
        router.tick().unwrap();
        assert_eq!(prompt_reads(&harness), 1);
        assert_eq!(app_owner_texts(&hub), sent);
    }
}

/// Where no bridge names a message's row as it is sent, its transcript entry does: without that a
/// chat drawn from the log shows both for good.
#[test]
fn app_names_the_row_of_what_was_sent_once_the_transcript_has_it() {
    // Alone, and two the harness took as one prompt.
    for sent in [&["Fix it"][..], &["Fix it", "Then tag it"]] {
        let (_directory, harness, hub, mut router) = app_fixture("idle");
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        for text in sent {
            app_text(&hub, &topic, text);
            router.tick().unwrap();
        }
        let rows = || -> Vec<Value> {
            let messages = app_messages(&hub).into_iter();
            let own = messages.filter(|message| message["from"] == "owner");
            own.map(|message| json!([message["sources"], message["said"]]))
                .collect()
        };
        assert_eq!(rows(), vec![json!([null, null]); sent.len()]);
        let at = now_ms();
        harness.lock().transcript_history = vec![json!({"owner":true,"text":sent.join("\n"),
            "ts_ms":at,"key":7,"source":"record/0"})];
        let before = hub.lock().recorded().len();
        commentary(&harness, "turn-1", "On it");
        router.tick().unwrap();
        assert_eq!(app_owner_texts(&hub), sent);
        assert_eq!(rows(), vec![json!([["record/0"], [at]]); sent.len()]);
        // An app that has them is told by an edit of each.
        let told = hub.lock().recorded().split_off(before).into_iter();
        let told = told.map(|(_, event)| serde_json::from_str::<Value>(&event).unwrap());
        let named = |event: &Value| {
            event["type"] == "edit" && event["message"]["sources"] == json!(["record/0"])
        };
        assert_eq!(told.filter(named).count(), sent.len());
    }
}

/// The sources of the owner's messages, oldest first.
fn app_rows(hub: &crate::app::Hub) -> Vec<Value> {
    let messages = app_messages(hub).into_iter();
    let own = messages.filter(|message| message["from"] == "owner");
    own.map(|message| message["sources"][0].clone()).collect()
}

/// The same two sent and joined twice are two rows, of two messages each.
#[test]
fn app_messages_joined_as_others_were_before_name_their_own_row() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let sent = ["Go on", "And test it"];
    let mut entries = Vec::new();
    let read = |router: &mut Router, entries: &[Value], turn: &str| {
        harness.lock().transcript_history = entries.to_vec();
        commentary(&harness, turn, "On it");
        router.tick().unwrap();
    };
    for round in 1..=2 {
        for text in sent {
            app_text(&hub, &topic, text);
            router.tick().unwrap();
        }
        entries.push(
            json!({"owner":true,"text":sent.join("\n"),"ts_ms":now_ms(),"key":round,
            "source":format!("record/{round}")}),
        );
        read(&mut router, &entries, &format!("turn-{round}"));
    }
    let rows = ["record/1", "record/1", "record/2", "record/2"];
    assert_eq!(app_rows(&hub), rows);
    assert_eq!(app_owner_texts(&hub).len(), 4);
    // Read again, nothing is new.
    let before = hub.lock().recorded().len();
    read(&mut router, &entries, "turn-3");
    assert_eq!(app_rows(&hub), rows);
    let told = hub.lock().recorded().split_off(before);
    let edits = told.iter().filter(|(_, event)| {
        let event: Value = serde_json::from_str(event).unwrap();
        event["type"] == "edit" && event["message"]["from"] == "owner"
    });
    assert_eq!(edits.count(), 0);
}

/// A chat drawn from the log shows the file of a send no bridge named, too.
#[test]
fn app_file_is_noted_for_the_row_the_transcript_names() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().native_images.insert("live-a".into());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "client-photo".into(),
        device: None,
        topic: Some(topic),
        text: Some("Look here".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: vec![crate::app::Attachment {
            kind: crate::app::AttachmentKind::Photo,
            mime: "image/png".into(),
            bytes: tiny_png(7),
            file_name: None,
            duration: None,
            marks: Vec::new(),
            video: None,
        }],
        marks: Vec::new(),
    })
    .unwrap();
    // Its picture is sent a tick later.
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(hub.media().carried("record/0").is_none());
    harness.lock().transcript_history = vec![json!({"owner":true,"text":"Look here",
        "ts_ms":now_ms(),"key":7,"source":"record/0"})];
    commentary(&harness, "turn-1", "On it");
    router.tick().unwrap();
    assert_eq!(app_rows(&hub), ["record/0"]);
    assert_eq!(hub.media().carried("record/0").unwrap().blobs.len(), 1);
}

/// What still waits is not what the terminal had before it was sent, though it says the same.
#[test]
fn app_message_that_waits_does_not_name_an_older_row() {
    for (text, before) in [("Go on", vec![]), ("And test it", vec!["Go on"])] {
        let (_directory, harness, hub, mut router) = app_fixture("running");
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        let mut sent = before.clone();
        sent.push(text);
        for prompt in &sent {
            let listed = json!({"prompt":prompt,"delivery":"waiting"});
            harness.lock().input_receipt =
                Some(json!({"id":"live-a","submitted":true,"prompt":prompt,"delivery":"waiting"}));
            harness.lock().prompts.push(listed);
            app_text(&hub, &topic, prompt);
            router.tick().unwrap();
        }
        let waits = |hub: &crate::app::Hub| {
            let messages = app_messages(hub).into_iter();
            let own =
                messages.filter(|message| message["from"] == "owner" && message["history"] != true);
            own.map(|message| (message["receipt"].clone(), message["sources"][0].clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            waits(&hub),
            vec![(json!("waiting"), Value::Null); sent.len()]
        );
        let entry = |ts_ms: i64, key: u64| {
            json!({"owner":true,"text":sent.join("\n"),"ts_ms":ts_ms,"key":key,
                "source":format!("record/{key}")})
        };
        let old = entry(now_ms() - 60_000, 1);
        harness.lock().transcript_history = vec![old.clone()];
        commentary(&harness, "turn-1", "On it");
        router.tick().unwrap();
        assert_eq!(
            waits(&hub),
            vec![(json!("waiting"), Value::Null); sent.len()],
            "{text}"
        );
    }
}

#[test]
fn app_history_shows_each_prompt_a_turn_joined_with_its_sender() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let hash = vendetta_protocol::reference::prompt_hash;
    let update = "Vendetta team update\n\n- \"web\" finished.";
    let sent = [update, "Ship it", "Then tag it"];
    {
        let mut h = harness.lock();
        h.transcript_history = vec![json!({"owner":true,"text":sent.join("\n\n"),
            "ts_ms":1_700_000_000_000_i64,"key":499,
            "origin":{"kind":"worker","name":"Team update"}})];
        h.prompts = sent
            .iter()
            .map(|text| {
                let kind = if *text == update { "worker" } else { "owner" };
                json!({"prompt":text,"conversation_key":"conversation-a","delivery":"read",
                    "origin":{"kind":kind},"text_hash":hash(text)})
            })
            .collect();
    }
    router.tick().unwrap();
    // A fresh chat has none of them: each shows, in the order sent.
    assert_eq!(app_owner_texts(&hub), sent);
    let origins: Vec<Value> = app_messages(&hub)
        .into_iter()
        .map(|message| message["origin"]["kind"].clone())
        .collect();
    assert_eq!(origins, [json!("worker"), Value::Null, Value::Null]);
}

/// What the core sends for the app's progress content, which always selects
/// reasoning: each thinking block a marked response of its own.
fn thinking(harness: &Arc<Mutex<Harness>>, turn: &str, text: &str) {
    let mut harness = harness.lock();
    let cursor = format!("progress-{}", harness.calls.len());
    harness.commentary.push_back(json!({
        "supported":true,"cursor":cursor,"turn_id":turn,"text":text,"reset":false,
    }));
}

fn app_progress(hub: &crate::app::Hub) -> Vec<Value> {
    app_messages(hub)
        .into_iter()
        .filter(|message| message["format"] == "progress")
        .collect()
}

#[test]
fn app_progress_carries_thinking_as_marked_responses_beside_unchanged_commentary() {
    let (directory, harness, hub, mut router) = app_fixture("running");
    // What lib.rs gives the app with `[plugins.app.progress] reasoning = false`.
    let content = vendetta_protocol::ProgressContent {
        commentary: true,
        reasoning: true,
        tool_calls: false,
        separate_responses: true,
        edits: false,
    };
    router.configure_progress(content);
    thinking(&harness, "turn-1", "");
    router.tick().unwrap();
    thinking(
        &harness,
        "turn-1",
        "\n\n\u{2029}\u{FDD0}Private plan\n\n> weigh it\u{2029}\n\n\u{2029}Looking at the cache",
    );
    router.tick().unwrap();
    let request = harness
        .lock()
        .calls
        .iter()
        .rev()
        .find(|(name, _)| name == "read_agent_progress")
        .unwrap()
        .1
        .clone();
    assert_eq!(request["content"], serde_json::to_value(content).unwrap());
    let first = app_progress(&hub);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(
        first[0]["responses"],
        json!(["Private plan\n\n> weigh it", "Looking at the cache"])
    );
    assert_eq!(first[0]["thinking"], json!([0]));
    assert_eq!(first[0]["text"], "");
    // Edits stay throttled; thinking arriving meanwhile waits for the next edit.
    thinking(
        &harness,
        "turn-1",
        "\n\n\u{2029}\u{FDD0}Second thought\u{2029}\n\n\u{2029}Found it",
    );
    router.tick().unwrap();
    assert_eq!(
        app_progress(&hub)[0]["responses"].as_array().unwrap().len(),
        2
    );
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let edited = app_progress(&hub);
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0]["id"], first[0]["id"]);
    assert_eq!(
        edited[0]["responses"],
        json!([
            "Private plan\n\n> weigh it",
            "Looking at the cache",
            "Second thought",
            "Found it"
        ])
    );
    assert_eq!(edited[0]["thinking"], json!([0, 2]));
    assert_eq!(edited[0]["same"].as_array().unwrap().len(), 4);
    // Thinking counts toward a message's 8,000 units: the turn continues in a
    // new message, and a block longer than that is cut and stays marked.
    thinking(
        &harness,
        "turn-1",
        &format!(
            "\n\n\u{2029}\u{FDD0}{}\u{2029}\n\n\u{2029}Newest words",
            "long thinking ".repeat(700)
        ),
    );
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let pages = app_progress(&hub);
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0], edited[0]);
    let windowed = &pages[1..];
    let responses: Vec<&str> = windowed[0]["responses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|response| response.as_str().unwrap())
        .collect();
    assert_eq!(responses.len(), 2, "{responses:?}");
    assert!(responses[0].starts_with("…\n") && responses[0].ends_with("long thinking"));
    assert_eq!(responses[1], "Newest words");
    assert_eq!(windowed[0]["thinking"], json!([0]));
    let units: usize = responses
        .iter()
        .map(|text| text.encode_utf16().count())
        .sum();
    assert!(units <= 8000, "{units}");
    // The final reply stays separate, and nothing of the turn persists.
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Final answer")], false),
    );
    router.tick().unwrap();
    let messages = app_messages(&hub);
    assert!(
        messages
            .iter()
            .any(|message| message["text"] == "Final answer"
                && message["format"] == "markdown"
                && message.get("thinking").is_none())
    );
    for needle in [
        "Private plan",
        "Second thought",
        "long thinking",
        "Found it",
    ] {
        assert!(
            files_containing(directory.path(), needle).is_empty(),
            "{needle}"
        );
    }
}

/// Each response of a running turn, and the reply that ends it, says which row of the message log
/// it becomes and when that was said, however it came and was cut.
#[test]
fn what_runs_and_the_reply_name_their_rows_in_the_log() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_progress(vendetta_protocol::ProgressContent {
        commentary: true,
        reasoning: true,
        tool_calls: true,
        separate_responses: true,
        edits: true,
    });
    let said = |text: &str, pieces: &[(&str, &str, i64)]| {
        thinking(&harness, "turn-1", text);
        let pieces = pieces.iter().map(|(words, source, ts_ms)| {
            json!({"at": text.find(words).unwrap(), "source": source, "ts_ms": ts_ms})
        });
        harness.lock().commentary.back_mut().unwrap()["pieces"] = pieces.collect();
    };
    said("", &[]);
    router.tick().unwrap();
    said(
        "\n\n\u{2029}\u{FDD0}Plan\u{2029}\n\n\u{2029}Same words\n\n⏺ Bash(ls)",
        &[("Plan", "a/0", 5), ("Same", "a/1", 5)],
    );
    router.tick().unwrap();
    said(
        "\n\n\u{2029}Same words\n\n\u{2029}Of no record",
        &[("Same", "b/0", 7)],
    );
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let shown = &app_progress(&hub)[0];
    let words = [
        "Plan",
        "Same words\n\n⏺ Bash(ls)",
        "Same words",
        "Of no record",
    ];
    assert_eq!(shown["responses"], json!(words));
    assert_eq!(shown["thinking"], json!([0]));
    assert_eq!(shown["sources"], json!(["a/0", "a/1", "b/0", ""]));
    // One of no record was said after the one before it, at the earliest.
    assert_eq!(shown["said"], json!([5, 5, 7, 7]));

    // One too long for a message is cut, and keeps its name.
    let long = format!("\n\n\u{2029}{}", "many words ".repeat(900));
    said(&long, &[("many", "c/0", 9)]);
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let shown = app_progress(&hub);
    let last = shown.last().unwrap();
    assert!(last["responses"][0].as_str().unwrap().starts_with("…\n"));
    assert_eq!(last["sources"], json!(["c/0"]));
    assert_eq!(last["said"], json!([9]));

    harness.lock().agents[0]["state"] = json!("idle");
    let mut end = batch("finished", &[("final", "Final answer")], false);
    end["messages"][0]["record"] = json!({"ts_ms": 11, "key": 3, "source": "d/0"});
    harness.lock().batches.insert(Some("baseline".into()), end);
    router.tick().unwrap();
    let messages = app_messages(&hub);
    let reply = messages
        .iter()
        .find(|message| message["text"] == "Final answer");
    assert_eq!(reply.unwrap()["sources"], json!(["d/0"]));
    assert_eq!(reply.unwrap()["said"], json!([11]));
}

#[test]
fn app_progress_continues_below_a_full_message_and_never_drops_a_response() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_progress(vendetta_protocol::ProgressContent {
        commentary: true,
        reasoning: true,
        tool_calls: false,
        separate_responses: true,
        edits: false,
    });
    let block = |name: &str| format!("\n\n\u{2029}\u{FDD0}{name} {}\u{2029}", "x".repeat(3000));
    let responses = |message: &Value| -> Vec<String> {
        message["responses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|response| {
                response
                    .as_str()
                    .unwrap()
                    .split(' ')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    thinking(&harness, "turn-1", "");
    router.tick().unwrap();
    for name in ["first", "second"] {
        thinking(&harness, "turn-1", &block(name));
        allow_progress_edit(&mut router);
        router.tick().unwrap();
    }
    let full = app_progress(&hub);
    assert_eq!(full.len(), 1);
    assert_eq!(responses(&full[0]), ["first", "second"]);
    // The third outgrows the message: it continues below, and the full one
    // keeps its responses.
    thinking(&harness, "turn-1", &block("third"));
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let pages = app_progress(&hub);
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(pages[0]["id"], full[0]["id"]);
    assert_eq!(pages[0]["responses"], full[0]["responses"]);
    assert_eq!(pages[0]["thinking"], full[0]["thinking"]);
    assert_eq!(responses(&pages[1]), ["third"]);
    assert_eq!(pages[1]["thinking"], json!([0]));
    // Responses that arrive between throttled edits all reach the next page.
    for name in ["fourth", "fifth"] {
        thinking(&harness, "turn-1", &block(name));
        router.tick().unwrap();
    }
    allow_progress_edit(&mut router);
    thinking(&harness, "turn-1", "");
    router.tick().unwrap();
    let pages = app_progress(&hub);
    assert_eq!(pages.len(), 3, "{pages:?}");
    assert_eq!(responses(&pages[1]), ["third"]);
    assert_eq!(responses(&pages[2]), ["fourth", "fifth"]);
    assert!(
        pages.iter().all(|page| !page.to_string().contains('…')),
        "no page lost its start"
    );
}

#[test]
fn app_chats_show_the_tool_calls_in_flight_or_the_newest_done() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    let progress_in = |turn: Option<&str>, tools: Value| {
        let mut harness = harness.lock();
        let cursor = format!("progress-{}", harness.calls.len());
        harness.commentary.push_back(json!({
            "supported":true,"cursor":cursor,"turn_id":turn,"text":"","reset":false,"tools":tools,
        }));
    };
    let progress = |tools: Value| progress_in(Some("turn-1"), tools);
    progress(json!([]));
    router.tick().unwrap();
    assert!(app_topic(&hub).get("tools").is_none());
    let build = json!([{"name":"Bash","detail":"cargo build"}]);
    progress(build.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["tools"], build);
    let both = json!([{"name":"Bash","detail":"cargo build"},{"name":"Read"}]);
    progress(both.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["tools"], both);
    let shown = |tools: &Value| {
        let hub = hub.lock();
        hub.recorded()
            .iter()
            .filter_map(|(_, text)| serde_json::from_str::<Value>(text).ok())
            .filter(|event| event["type"] == "topic" && event["topic"]["tools"] == *tools)
            .count()
    };
    progress(both.clone());
    router.tick().unwrap();
    assert_eq!(shown(&both), 1, "an unchanged list sends nothing");
    progress(json!([]));
    router.tick().unwrap();
    assert!(
        app_topic(&hub).get("tools").is_none(),
        "answered calls leave"
    );
    let finished = json!([{"name":"Read","done":true}]);
    progress(finished.clone());
    router.tick().unwrap();
    assert_eq!(
        app_topic(&hub)["tools"],
        finished,
        "the newest, done, stays"
    );
    progress(build.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["tools"], build);
    // Its turn over, the agent still runs while its subagents work: their calls.
    progress_in(None, both.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["tools"], both);
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    assert!(
        app_topic(&hub).get("tools").is_none(),
        "a chat not running has none"
    );
    assert!(
        app_messages(&hub)
            .iter()
            .all(|message| !message.to_string().contains("cargo build")),
        "never history"
    );
}

#[test]
fn app_chats_show_their_working_subagents_whatever_their_state() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    let progress = |turn: Option<&str>, subagents: Value| {
        let mut harness = harness.lock();
        let cursor = format!("progress-{}", harness.calls.len());
        harness.commentary.push_back(json!({
            "supported":true,"cursor":cursor,"turn_id":turn,"text":"","reset":false,"tools":[],
            "subagents":subagents,
        }));
    };
    progress(Some("turn-1"), json!([]));
    router.tick().unwrap();
    assert!(app_topic(&hub).get("subagents").is_none());
    let review = json!([{"id":"child","description":"Review the diff","status":"running","kind":"Explore",
        "model":"claude-sonnet-5-5","started_ms":1700000000000_i64,"tools":[{"name":"Read","detail":"src/lib.rs"}]}]);
    progress(Some("turn-1"), review.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["subagents"], review);
    // The turn ended; a background subagent still works, and the chat shows it.
    harness.lock().agents = vec![agent("idle")];
    progress(None, review.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["state"], "idle");
    assert_eq!(app_topic(&hub)["subagents"], review);
    let waiting = json!([{"id":"child","description":"Review the diff","status":"waiting"}]);
    progress(None, waiting.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["subagents"], waiting);
    progress(None, json!([]));
    router.tick().unwrap();
    assert!(
        app_topic(&hub).get("subagents").is_none(),
        "a finished one leaves"
    );
    progress(None, review.clone());
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["subagents"], review);
    prepare_dead_resume(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(app_topic(&hub)["state"], "exited");
    assert!(
        app_topic(&hub).get("subagents").is_none(),
        "an exited agent's ended with it"
    );
    assert!(
        app_messages(&hub)
            .iter()
            .all(|message| !message.to_string().contains("Review the diff")),
        "never history"
    );
}

#[test]
fn app_progress_after_an_owner_prompt_starts_below_it() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "First update");
    harness.lock().commentary.back_mut().unwrap()["pieces"] =
        json!([{"at": 2, "source": "record", "ts_ms": 5}]);
    router.tick().unwrap();
    let progress = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message["format"] == "progress")
            .collect()
    };
    let first = progress(&hub);
    assert_eq!(first.len(), 1, "{first:?}");
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let prompt = app_text(&hub, &topic, "also check the cache");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Second update");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let after = progress(&hub);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0]["id"], first[0]["id"]);
    assert!(after[0]["responses"].to_string().contains("First update"));
    let newer = &after[1];
    assert!(newer["responses"].to_string().contains("Second update"));
    assert!(!newer["responses"].to_string().contains("First update"));
    // It says no time itself, as a tool line: that of what came before.
    assert_eq!(newer["said"], json!([5]));
    let id = |value: &Value| value["id"].as_str().unwrap().parse::<u64>().unwrap();
    assert!(id(newer) > prompt.parse::<u64>().unwrap());
}

#[test]
fn app_master_replies_leave_the_task_list_to_the_tasks_screen() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("original", 2).to_string(),
    )
    .unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Answer")], false),
    );
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    while !router.drain(0, &agent).unwrap() {}
    let texts: Vec<String> = app_messages(&hub)
        .iter()
        .filter_map(|message| message["text"].as_str().map(str::to_owned))
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("Answer")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("Private task")),
        "{texts:?}"
    );
}

#[test]
fn a_confirmed_local_deletion_removes_the_exited_conversations_app_chat() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let cursor = hub.lock().seq;
    // A request for another platform's topic is that router's to settle,
    // as is one for a conversation that had no topic at all.
    let mut foreign = local_request(&mut router, &harness, DeletionState::Ready);
    foreign.id = "1-1-2".into();
    foreign.topics[0].account = "telegram-bot".into();
    let mut topicless = foreign.clone();
    topicless.id = "1-1-3".into();
    topicless.topics.clear();
    harness.lock().deletions.extend([foreign, topicless]);
    harness.lock().agents.clear();
    router.tick().unwrap();
    assert!(router.state.topics[0].deleted);
    let states: Vec<_> = harness
        .lock()
        .deletions
        .iter()
        .map(|request| request.state)
        .collect();
    assert_eq!(
        states,
        [
            DeletionState::Deleted,
            DeletionState::Ready,
            DeletionState::Ready
        ]
    );
    let state = hub.lock();
    assert!(state.topic(&topic).is_none());
    assert!(state.recorded().iter().any(|(seq, event)| {
        let event: Value = serde_json::from_str(event).unwrap();
        *seq > cursor && event["type"] == "topic_deleted" && event["topic"] == topic
    }));
}

#[test]
fn app_delete_asks_in_the_chat_and_no_keeps_the_agent() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    app_text(&hub, &topic, "/delete");
    router.tick().unwrap();
    let question = app_messages(&hub)
        .into_iter()
        .rev()
        .find(|message| message["buttons"].is_array())
        .expect("deletion question");
    assert_eq!(
        question["text"],
        "Delete this agent and its chat, including all messages?"
    );
    assert!(app_press(&hub, &topic, "No, keep"));
    router.tick().unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert_eq!(harness.lock().agents[0]["id"], "live-a");
    app_topic(&hub);
}

#[test]
fn an_agent_stopped_from_the_app_exits_its_chat_quietly_and_a_prompt_resumes_it() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let shown = app_messages(&hub).len();
    // The app's stop went through the core's guarded shutdown; the router only
    // sees the process gone, as after any exit.
    prepare_dead_resume(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(app_topic(&hub)["state"], "exited");
    assert!(router.state.topics[0].closed);
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(app_messages(&hub).len(), shown);
    assert!(mutations(&harness).is_empty());
    app_text(&hub, &topic, "continue saved work");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".to_owned(),
            json!({"id":"resumed","text":"continue saved work"})
        )]
    );
}

/// Given to the process its worker resumed, or shown as refused with why.
#[test]
fn app_a_message_to_an_ended_chat_of_another_worker_is_given_once_or_refused() {
    for (target, given) in [("$1:@1.%1", true), ("$1:@1.%2", false)] {
        let (_directory, harness, hub, mut router) = app_fixture("idle");
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        prepare_dead_resume(&harness);
        resume_elsewhere(&harness, target);
        let id = app_text(&hub, &topic, "continue there");
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert_eq!(resume_calls(&harness).len(), 1, "{target}");
        let sent = (
            "send_message".to_owned(),
            json!({"id":"resumed","text":"continue there"}),
        );
        let expected = if given { vec![sent] } else { vec![] };
        assert_eq!(mutations(&harness), expected, "{target}");
        let shown = app_messages(&hub);
        let shown = shown
            .iter()
            .find(|message| message["id"] == id.as_str())
            .unwrap();
        if given {
            assert_eq!(shown["outcome"], "accepted", "{shown}");
        } else {
            assert_eq!(shown["outcome"], "rejected", "{shown}");
            assert!(shown["reason"].is_string(), "{shown}");
        }
    }
}

fn app_reply(hub: &crate::app::Hub, topic: &str, reply_to: &str, text: &str) -> String {
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: format!("reply-{text}"),
        device: None,
        topic: Some(topic.into()),
        text: Some(text.into()),
        reply_to: Some(reply_to.into()),
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap()
}

fn sent_prompts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect()
}

/// Every file under `directory`, for checking nothing of a conversation persists.
fn files_containing(directory: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else if String::from_utf8_lossy(&fs::read(&path).unwrap()).contains(needle) {
            found.push(path);
        }
    }
    found
}

#[test]
fn app_text_replies_quote_owner_messages_agent_replies_and_responses() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    for state in ["idle", "running"] {
        let (directory, harness, hub, mut router) = app_fixture(state);
        harness.lock().transcript_history = vec![json!({
            "owner": false, "text": "Looking at the chat list first",
            "ts_ms": 1_700_000_000_000_i64, "key": 7, "response": true,
        })];
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch(
                "next",
                &[("m1", "Chats now open from a cached snapshot.")],
                false,
            ),
        );
        router.tick().unwrap();
        let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
        let agent: Agent = serde_json::from_value(harness.lock().agents[0].clone()).unwrap();
        while !router.drain(0, &agent).unwrap() {}
        let messages = app_messages(&hub);
        let id = |message: Option<&Value>| message.unwrap()["id"].as_str().unwrap().to_owned();
        let response = id(messages
            .iter()
            .find(|message| message["history"] == true && message["format"] == "progress"));
        let answer = id(messages
            .iter()
            .find(|message| message["format"] == "markdown" && message["history"].is_null()));
        let original = app_text(&hub, &topic, ORIGINAL);
        router.tick().unwrap();
        let replies = [
            (original, "Did you see this?"),
            (answer, "Since when?"),
            (format!("{response}~0"), "Why there?"),
        ];
        for (target, text) in &replies {
            app_reply(&hub, &topic, target, text);
            router.tick().unwrap();
        }
        assert_eq!(
            sent_prompts(&harness),
            [
                ORIGINAL.to_owned(),
                format!("Replied-to message from the user (quoted context):\n\"{ORIGINAL}\"\n\nCurrent message:\nDid you see this?"),
                "Replied-to message from the agent (quoted context):\n\"Chats now open from a cached snapshot.\"\n\nCurrent message:\nSince when?".to_owned(),
                "Replied-to message from the agent (quoted context):\n\"Looking at the chat list first\"\n\nCurrent message:\nWhy there?".to_owned(),
            ],
            "{state}"
        );
        // Devices show each reply as written, bound to the message it answers.
        let shown = app_messages(&hub);
        for (target, text) in &replies {
            let reply = shown
                .iter()
                .find(|message| message["text"] == *text)
                .unwrap();
            assert_eq!(
                (reply["reply_to"].as_str(), reply["outcome"].as_str()),
                (Some(target.as_str()), Some("accepted"))
            );
        }
        assert!(!files_containing(directory.path(), "Worker").is_empty());
        for needle in ["snappy", "cached snapshot", "chat list first", "see this"] {
            assert!(
                files_containing(directory.path(), needle).is_empty(),
                "{needle}"
            );
        }
    }
}

#[test]
fn app_replies_to_unavailable_messages_or_responses_are_refused_not_sent_bare() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let original = app_text(&hub, &topic, "first");
    router.tick().unwrap();
    for target in [
        "999".to_owned(),
        format!("{original}~0"),
        format!("{original}~x"),
        "~".to_owned(),
    ] {
        let error = hub
            .submit(crate::app::OwnerInput {
                page_marks: None,
                preamble: None,
                postscript: None,
                client_id: target.clone(),
                device: None,
                topic: Some(topic.clone()),
                text: Some("Did you see this?".into()),
                reply_to: Some(target.clone()),
                progress_item: None,
                page: None,
                attachments: Vec::new(),
                marks: Vec::new(),
            })
            .unwrap_err();
        assert!(
            error.to_string().contains("no longer available"),
            "{target}: {error}"
        );
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["first"]);
}

#[test]
fn app_a_text_reply_restores_an_exited_conversation_with_its_quote() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let original = app_text(&hub, &topic, "Profile the chat list");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(app_topic(&hub)["state"], "exited");
    app_reply(&hub, &topic, &original, "Any results?");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
    assert_eq!(
        mutations(&harness).last().unwrap(),
        &(
            "send_message".to_owned(),
            json!({"id": "resumed", "text": "Replied-to message from the user (quoted context):\n\"Profile the chat list\"\n\nCurrent message:\nAny results?"})
        )
    );
}

#[test]
fn app_text_from_a_page_reaches_the_agent_after_a_line_naming_the_page() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let pages = directory.path().join("pages");
    fs::create_dir_all(&pages).unwrap();
    fs::write(
        pages.join("2026-10-29-arms.html"),
        "<title>Arms + Core</title>",
    )
    .unwrap();
    hub.lock().pages = pages.clone();
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let blob = crate::app::current_page_blob(&pages, "2026-10-29-arms").unwrap();
    let id = hub
        .submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "page-1".into(),
            device: None,
            topic: Some(topic.clone()),
            text: Some("EZ curl 32.5x12, 32.5x11".into()),
            reply_to: None,
            progress_item: None,
            attachments: Vec::new(),
            page: Some(blob),
            marks: Vec::new(),
        })
        .unwrap();
    router.tick().unwrap();
    let path = fs::canonicalize(pages.join("2026-10-29-arms.html")).unwrap();
    assert_eq!(
        sent_prompts(&harness),
        [format!(
            "Sent from the Vendetta page \"Arms + Core\" ({}):\nEZ curl 32.5x12, 32.5x11",
            path.display()
        )]
    );
    let owner = app_messages(&hub)
        .into_iter()
        .find(|message| message["id"] == id)
        .unwrap();
    assert_eq!(owner["page"], "Arms + Core");
    assert_eq!(owner["text"], "EZ curl 32.5x12, 32.5x11");
    assert_eq!(owner["outcome"], "accepted");
    assert!(files_containing(directory.path(), "32.5x11").is_empty());
}

/// A reply's link to its worker's own page attaches the page however it is
/// written, bare as well as in Markdown, and keeps its words.
#[test]
fn app_replies_attach_the_page_they_link_bare_or_not() {
    let state = tempfile::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("linked pages");
    instance.set_var("XDG_STATE_HOME", state.path());
    instance.run(|| {
        let (_directory, harness, hub, mut router) = app_fixture("idle");
        let pages = vendetta_chat_router::pages_directory();
        fs::create_dir_all(&pages).unwrap();
        fs::write(pages.join("leg_day [2].html"), "<title>Legs</title>").unwrap();
        harness.lock().app_url = Some("wss://desk.ts.net:8743/v1".into());
        router.tick().unwrap();
        let web = "https://desk.ts.net:8743/?page=leg_day%20%5B2%5D";
        let file = format!("file://{}", pages.join("leg_day%20[2].html").display());
        for (step, (written, shown)) in [
            (
                format!("Done: {web}."),
                format!("Done: [leg\\_day \\[2\\]]({file})."),
            ),
            (format!("See <{web}>"), format!("See <{file}>")),
            (format!("[Legs]({web})"), format!("[Legs]({file})")),
        ]
        .into_iter()
        .enumerate()
        {
            let from = match step {
                0 => "baseline".to_owned(),
                step => format!("next-{}", step - 1),
            };
            harness.lock().batches.insert(
                Some(from),
                batch(
                    &format!("next-{step}"),
                    &[(&format!("m{step}"), &written)],
                    false,
                ),
            );
            for _ in 0..3 {
                router.tick().unwrap();
            }
            let reply = app_messages(&hub).pop().unwrap();
            assert_eq!(reply["text"], shown, "{written}");
            let blobs = reply["blobs"].as_array().map_or(0, Vec::len);
            assert_eq!(blobs, 1, "{written}: {reply}");
            assert_eq!(reply["blobs"][0]["mime"], "text/html", "{written}");
        }
    });
}

/// An alert as the worker lists it, set `ahead_ms` before it is due.
fn listed_alert(
    id: u64,
    text: &str,
    sound: &str,
    conversation: Option<&str>,
    ahead_ms: i64,
    state: &str,
) -> Value {
    json!({"id": id, "text": text, "sound": sound, "conversation_key": conversation,
           "set_ms": 1_800_000_000_000_i64, "at_ms": 1_800_000_000_000_i64 + ahead_ms,
           "state": state})
}

fn app_alerts(hub: &crate::app::Hub) -> Vec<Value> {
    app_messages(hub)
        .into_iter()
        .filter(|message| message.get("alert").is_some())
        .collect()
}

#[test]
fn notes_written_after_start_reach_their_chat_once_quietly() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let note = |id: u64, conversation: &str, text: &str| json!({"id": id, "conversation_key": conversation, "text": text});
    // Written before the router started: never replayed.
    harness.lock().notes = vec![note(1, "conversation-a", "Old note")];
    router.tick().unwrap();
    router.tick().unwrap();
    let said = |hub: &crate::app::Hub| -> Vec<String> {
        app_messages(hub)
            .iter()
            .filter_map(|message| message["text"].as_str().map(str::to_owned))
            .filter(|text| text.contains("note") || text.contains("Reloaded"))
            .collect()
    };
    assert!(said(&hub).is_empty(), "{:?}", said(&hub));
    harness.lock().notes = vec![
        note(1, "conversation-a", "Old note"),
        note(
            2,
            "conversation-a",
            "Reloaded to pick up new tools from Georgi",
        ),
        note(3, "conversation-gone", "A note for no chat"),
    ];
    inbox.push(vendetta_protocol::Event::Notes);
    router.tick().unwrap();
    assert_eq!(said(&hub), ["Reloaded to pick up new tools from Georgi"]);
    // A quiet line: no push, unread, or badge.
    let shown = app_messages(&hub);
    assert_eq!(shown.last().unwrap()["quiet"], true);
    assert!(receiver.try_recv().is_err());
    assert_eq!(hub.lock().unread(), 0);
    // Each goes once.
    inbox.push(vendetta_protocol::Event::Notes);
    router.tick().unwrap();
    inbox.push(vendetta_protocol::Event::Resync);
    router.tick().unwrap();
    assert_eq!(said(&hub).len(), 1);
}

#[test]
fn notes_between_people_show_in_the_chat_push_whom_they_mention_and_never_reach_the_agent() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    // Ana shares the chat with Bob.
    harness.lock().agents[0]["shares"] = json!([{"id": "s-1", "person": "bob", "name": "Bob"}]);
    // This person is Ana, as the worker that keeps the notes says.
    let person = |name: &str| {
        let mut person = json!({"name": name, "display_name": name.to_uppercase()});
        if name == "ana" {
            person["me"] = json!(true);
        }
        person
    };
    let note = |id: u64, at_ms: i64, from: &str, text: &str, mentions: &[&str]| {
        json!({"id": id, "at_ms": at_ms, "from": person(from), "text": text,
            "mentions": mentions.iter().map(|name| person(name)).collect::<Vec<_>>()})
    };
    // Written before this plugin started: read back, never pushed.
    harness.lock().person_notes = vec![note(1_000, 1, "bob", "Earlier", &["ana"])];
    router.tick().unwrap();
    router.tick().unwrap();
    let notes = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message.get("note").is_some())
            .collect()
    };
    let shown = notes(&hub);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["history"], true);
    assert_eq!(shown[0]["from"], "owner");
    assert_eq!(shown[0]["note"]["by"], person("bob"));
    assert_eq!(shown[0]["note"]["mentions"][0]["me"], true);
    assert!(receiver.try_recv().is_err());

    let now = chrono::Utc::now().timestamp_millis();
    harness.lock().person_notes = vec![
        note(1_000, 1, "bob", "Earlier", &["ana"]),
        note(
            now as u64 * 1000,
            now,
            "bob",
            "Look at the build @Ana",
            &["ana"],
        ),
        note(now as u64 * 1000 + 1, now, "ana", "On it @Bob", &["bob"]),
    ];
    harness.lock().calls.clear();
    inbox.push(vendetta_protocol::Event::PersonNotes {
        conversation_key: "conversation-a".into(),
    });
    router.tick().unwrap();
    let shown = notes(&hub);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert_eq!(shown[1]["text"], "Look at the build @Ana");
    assert!(shown[1].get("history").is_none());
    assert_eq!(shown[2]["note"]["by"]["me"], true);
    // Only the note that mentions Ana, by someone else, pushes.
    let pushed = receiver.try_recv().unwrap();
    assert_eq!(pushed.body, "BOB: Look at the build @Ana");
    assert_eq!(pushed.mention.as_deref(), Some("BOB"));
    assert_eq!(crate::apns::wording(false, &pushed).1, "BOB mentioned you");
    assert!(receiver.try_recv().is_err());
    // Nothing went to the agent.
    let calls: Vec<String> = harness
        .lock()
        .calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    assert!(
        !calls
            .iter()
            .any(|name| matches!(name.as_str(), "send_message" | "send_image")),
        "{calls:?}"
    );
    // Each note goes once; a muted chat pushes none.
    inbox.push(vendetta_protocol::Event::Resync);
    router.tick().unwrap();
    assert_eq!(notes(&hub).len(), 3);
    harness.lock().agents[0]["muted"] = json!(true);
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    harness
        .lock()
        .person_notes
        .push(note(now as u64 * 1000 + 2, now, "bob", "Again", &["ana"]));
    inbox.push(vendetta_protocol::Event::PersonNotes {
        conversation_key: "conversation-a".into(),
    });
    router.tick().unwrap();
    assert_eq!(notes(&hub).len(), 4);
    assert!(receiver.try_recv().is_err());
}

/// The worker that keeps a chat's notes is away: they are asked for once, not
/// at every tick, and again on news of the chat or once it is listed again.
#[test]
fn notes_that_cannot_be_read_are_not_asked_for_at_every_tick() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let shares = json!([{"id": "s-1", "person": "bob", "name": "Bob"}]);
    let bob = json!({"name": "bob", "display_name": "Bob"});
    let ana = json!({"name": "ana", "display_name": "Ana", "me": true});
    let note = |id: u64| json!({"id": id, "at_ms": 1, "from": bob, "text": format!("Note {id}"), "mentions": [ana]});
    {
        let mut harness = harness.lock();
        harness.agents[0]["shares"] = shares.clone();
        harness.person_notes = vec![note(1)];
        harness.fail_person_notes = Some("worker_unreachable: b is not linked");
    }
    let asked = || {
        let harness = harness.lock();
        let calls = harness.calls.iter();
        calls.filter(|(name, _)| name == "person_notes").count()
    };
    let shown = || {
        let messages = app_messages(&hub);
        messages.iter().filter(|m| m.get("note").is_some()).count()
    };
    for _ in 0..5 {
        router.tick().unwrap();
    }
    assert_eq!((asked(), shown()), (1, 0));

    // News of the chat: its worker is there.
    harness.lock().fail_person_notes = None;
    inbox.push(vendetta_protocol::Event::PersonNotes {
        conversation_key: "conversation-a".into(),
    });
    router.tick().unwrap();
    assert_eq!((asked(), shown()), (2, 1));

    // Gone from the listing with its worker, and back with a note written meanwhile.
    for listed in [json!([]), shares] {
        harness.lock().agents[0]["shares"] = listed;
        inbox.push(vendetta_protocol::Event::Agents);
        router.tick().unwrap();
        router.tick().unwrap();
        harness.lock().person_notes = vec![note(1), note(2)];
    }
    assert_eq!((asked(), shown()), (3, 2));
}

#[test]
fn app_alerts_fired_after_start_sound_once_in_the_chat_that_set_them() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let fired = |id: u64, text: &str, sound: &str, conversation: Option<&str>| {
        listed_alert(id, text, sound, conversation, 0, "fired")
    };
    // Fired before the router started: never replayed.
    harness.lock().alerts = vec![fired(5, "Old", "ping", Some("conversation-a"))];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    router.tick().unwrap();
    assert!(app_alerts(&hub).is_empty());

    // A device in the foreground plays it live; the others get the push.
    hub.lock().set_foreground(1, true, Some(topic.clone()));
    hub.lock().devices.insert(1, "watching".into());
    harness.lock().alerts = vec![
        fired(7, "Back to work", "chime", None),
        fired(9, "Start set 3", "bell", Some("conversation-a")),
        fired(8, "Lost chat", "alarm", Some("conversation-gone")),
        fired(5, "Old", "ping", Some("conversation-a")),
    ];
    // Nothing is read until the worker reports a fired alert.
    harness.lock().calls.clear();
    router.tick().unwrap();
    assert!(app_alerts(&hub).is_empty());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "alerts")
    );
    inbox.push(vendetta_protocol::Event::Alerts);
    router.tick().unwrap();
    let alerts = app_alerts(&hub);
    let shown: Vec<(Value, Value, Value)> = alerts
        .iter()
        .map(|alert| {
            (
                alert["text"].clone(),
                alert["alert"].clone(),
                alert["topic"].clone(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (json!("Lost chat"), json!("alarm"), Value::Null),
            (json!("Start set 3"), json!("bell"), json!(topic)),
            (json!("Back to work"), json!("chime"), Value::Null),
        ],
        "oldest first, each in its conversation's chat or the root chat"
    );
    assert!(
        alerts
            .iter()
            .all(|alert| alert["from"] == "agent" && alert["format"] == "plain")
    );
    // Alerts count as unread, in an agent's chat: the apps count none in the root chat.
    assert_eq!(hub.lock().unread(), 1);
    let pushes: Vec<crate::apns::Notice> = receiver.try_iter().collect();
    assert_eq!(pushes.len(), 3);
    let set = pushes
        .iter()
        .find(|notice| notice.body == "Start set 3")
        .unwrap();
    assert_eq!(set.sound, Some(crate::app_wire::AlertSound::Bell));
    assert_eq!(set.except, ["watching"]);
    assert_eq!(set.topic.as_deref(), Some(topic.as_str()));

    // Each is delivered once.
    inbox.push(vendetta_protocol::Event::Alerts);
    router.tick().unwrap();
    inbox.push(vendetta_protocol::Event::Resync);
    router.tick().unwrap();
    assert_eq!(app_alerts(&hub).len(), 3);
}

#[test]
fn app_timers_count_down_ring_in_place_or_stop_and_only_once() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let alert = |id, text, ahead_ms, state| {
        listed_alert(id, text, "bell", Some("conversation-a"), ahead_ms, state)
    };
    // Waiting before the router started: no timer.
    harness.lock().alerts = vec![alert(3, "Earlier", 60_000, "pending")];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let timers = |hub: &crate::app::Hub| -> Vec<Value> {
        app_messages(hub)
            .into_iter()
            .filter(|message| message.get("timer").is_some())
            .collect()
    };
    let mut changed = |alerts: Vec<Value>| {
        harness.lock().alerts = alerts;
        inbox.push(vendetta_protocol::Event::Alerts);
        router.tick().unwrap();
    };
    // Set ten seconds or more ahead, a timer starts quietly; sooner, nothing shows yet.
    changed(vec![
        alert(6, "Back to work", 25 * 60_000, "pending"),
        alert(5, "Soon", 9_999, "pending"),
        alert(4, "Rest over", 90_000, "pending"),
        alert(3, "Earlier", 60_000, "pending"),
    ]);
    let shown = timers(&hub);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(
        (&shown[0]["text"], &shown[0]["topic"], &shown[0]["timer"]),
        (
            &json!("Rest over"),
            &json!(topic),
            &json!({"id": "4", "ends_ms": 1_800_000_090_000_i64, "state": "running"})
        )
    );
    assert!(shown.iter().all(|timer| timer.get("alert").is_none()));
    assert_eq!(shown[1]["timer"]["id"], "6");
    assert!(receiver.try_recv().is_err(), "no push");
    // Quiet, but each is news as it starts, as the apps count it.
    assert_eq!(hub.lock().unread(), 2, "unread as the apps count it");

    // When due, the timer rings in place; a cancelled one stops silently.
    changed(vec![
        alert(6, "Back to work", 25 * 60_000, "cancelled"),
        alert(4, "Rest over", 90_000, "fired"),
        alert(5, "Soon", 9_999, "fired"),
        alert(3, "Earlier", 60_000, "fired"),
    ]);
    let shown = timers(&hub);
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0]["timer"]["state"], "done");
    assert_eq!(shown[0]["alert"], "bell");
    assert_eq!(shown[1]["timer"]["state"], "cancelled");
    assert!(shown[1].get("alert").is_none());
    let rung: Vec<String> = app_alerts(&hub)
        .iter()
        .map(|message| message["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        rung,
        ["Rest over", "Earlier", "Soon"],
        "the timer keeps its place"
    );
    // Handed on in the order they changed.
    let pushes: Vec<crate::apns::Notice> = receiver.try_iter().collect();
    let bodies: Vec<&str> = pushes.iter().map(|notice| notice.body.as_str()).collect();
    assert_eq!(bodies, ["Earlier", "Soon", "Rest over"]);
    assert!(pushes.iter().all(|notice| notice.sound.is_some()));
    // Every timer counted from its start, the cancelled one too, as the apps
    // count them; one that rings is not counted again.
    assert_eq!(pushes[2].badge, 4, "a rung timer counts once");
    assert_eq!(hub.lock().unread(), 4);
    // Each change is handed on once.
    inbox.push(vendetta_protocol::Event::Alerts);
    router.tick().unwrap();
    assert_eq!(app_alerts(&hub).len(), 3);
    assert!(receiver.try_recv().is_err());
}

/// Another worker's timer counts on while that worker is away, and stops once it
/// left the fleet: nothing is there to ring it.
#[test]
fn an_app_timer_of_a_worker_that_left_the_fleet_stops() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    let mut read = |alerts: Vec<Value>, workers: Value| {
        harness.lock().alerts = alerts;
        harness.lock().workers = Some(json!({ "workers": workers }));
        inbox.push(vendetta_protocol::Event::Alerts);
        router.tick().unwrap();
        let messages = app_messages(&hub);
        let timer = messages.iter().find(|shown| shown.get("timer").is_some());
        timer.unwrap()["timer"]["state"].clone()
    };
    let mut timer = listed_alert(4, "Rest", "bell", Some("conversation-a"), 90_000, "pending");
    timer["worker"] = json!("00112233aabbccdd");
    let known = json!([{"id": "00112233aabbccdd", "name": "svc-a", "state": "unreachable"}]);
    assert_eq!(read(vec![timer], known.clone()), "running");
    assert_eq!(read(vec![], known.clone()), "running");
    assert_eq!(read(vec![], known), "running");
    assert_eq!(read(vec![], json!([])), "cancelled");
}

#[test]
fn app_root_chat_alerts_and_timers_name_their_source() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let with = |mut alert: Value, origin: Value| {
        alert["origin"] = origin;
        alert
    };
    let agent = json!({"kind": "agent", "name": "Coach", "conversation_key": "conversation-a"});
    let process = json!({"kind": "process", "name": "bambu-watch-p1p"});
    let plugin = json!({"kind": "plugin", "name": "github"});
    router.tick().unwrap();
    let chat = app_topic(&hub);
    router.tick().unwrap();
    let mut changed = |alerts: Vec<Value>| {
        harness.lock().alerts = alerts;
        inbox.push(vendetta_protocol::Event::Alerts);
        router.tick().unwrap();
    };
    changed(vec![
        with(
            listed_alert(4, "Review done", "ping", None, 60_000, "pending"),
            plugin.clone(),
        ),
        with(
            listed_alert(
                3,
                "Lost chat",
                "alarm",
                Some("conversation-gone"),
                0,
                "fired",
            ),
            agent.clone(),
        ),
        with(
            listed_alert(2, "Set 3", "bell", Some("conversation-a"), 0, "fired"),
            agent.clone(),
        ),
        with(
            listed_alert(1, "Print done", "chime", None, 0, "fired"),
            process.clone(),
        ),
    ]);
    let origin = |text: &str| {
        app_messages(&hub)
            .into_iter()
            .find(|message| message["text"] == text)
            .unwrap_or_else(|| panic!("{text} shown"))
            .get("origin")
            .cloned()
    };
    assert_eq!(
        origin("Print done"),
        Some(json!({"kind": "process", "name": "bambu-watch-p1p"}))
    );
    assert_eq!(
        origin("Review done"),
        Some(json!({"kind": "plugin", "name": "github"}))
    );
    assert_eq!(origin("Set 3"), None, "an agent's chat is the agent");
    assert_eq!(
        origin("Lost chat"),
        None,
        "an agent's alert names no source"
    );
    let titles = |receiver: &std::sync::mpsc::Receiver<crate::apns::Notice>| -> Vec<(String, String, Option<String>)> {
        receiver
            .try_iter()
            .map(|notice| (notice.body, notice.title, notice.subtitle))
            .collect()
    };
    let pushed = titles(&receiver);
    assert_eq!(pushed.len(), 3, "{pushed:?}");
    assert_eq!(
        pushed[0],
        (
            "Print done".to_owned(),
            "From bambu-watch-p1p".to_owned(),
            None
        )
    );
    assert_eq!(
        pushed[1].1,
        chat["title"].as_str().unwrap(),
        "titled as its chat"
    );
    assert_eq!(pushed[2].1, "Vendetta");
    // The timer rings in place, titled with its source.
    changed(vec![with(
        listed_alert(4, "Review done", "ping", None, 60_000, "fired"),
        plugin,
    )]);
    assert_eq!(
        origin("Review done"),
        Some(json!({"kind": "plugin", "name": "github"}))
    );
    assert_eq!(
        titles(&receiver),
        [("Review done".to_owned(), "From github".to_owned(), None)]
    );
}

fn tiny_png(shade: u8) -> Vec<u8> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 4, 2);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[shade; 8]).unwrap();
    }
    png
}

#[test]
fn app_marks_reach_the_agent_after_the_message_is_gone() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().native_images.insert("live-a".into());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    // What the agent sent, kept as its live delivery keeps it; the message
    // itself went with a restart.
    let video_path = directory.path().join("intro.mp4");
    fs::copy(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
        &video_path,
    )
    .unwrap();
    let (video, photo) = {
        let mut media = hub.media();
        let staged = crate::media_store::Store::stage_media(
            media.directory(),
            &video_path,
            vendetta_media::video::Linked::Video,
        )
        .unwrap();
        let video = media.commit(staged, Some(&topic)).unwrap();
        media
            .record_export(Some(&topic), "a1", &video_path, &video)
            .unwrap();
        let image = vendetta_media::Image::from_bytes(tiny_png(9)).unwrap();
        let photo = media
            .pin_image(&image, Some("plot.png".into()), Some(&topic), false)
            .unwrap();
        (video, photo)
    };
    let mark = |number: u32, blob: &str| crate::app_wire::Mark {
        number,
        blob: blob.into(),
        note: format!("note {number}"),
        at_ms: None,
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let marks = vec![
        crate::app_wire::Mark {
            at_ms: Some(500),
            rect: Some(crate::app_wire::MarkRect {
                x: 0.25,
                y: 0.5,
                w: 0.5,
                h: 0.25,
            }),
            ..mark(1, &video)
        },
        crate::app_wire::Mark {
            start_ms: Some(100),
            end_ms: Some(900),
            ..mark(2, &video)
        },
        crate::app_wire::Mark {
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: Some(crate::app_wire::MarkStroke {
                width: 0.1,
                points: vec![[0.2, 0.2], [0.6, 0.4]],
            }),
            ..mark(3, &photo)
        },
    ];
    let picture = |shade: u8, marks: Vec<u32>| crate::app::Attachment {
        kind: crate::app::AttachmentKind::Photo,
        mime: "image/png".into(),
        bytes: tiny_png(shade),
        file_name: None,
        duration: None,
        marks,
        video: None,
    };
    let send = |marks: Vec<crate::app_wire::Mark>, pictures: Vec<crate::app::Attachment>| {
        hub.submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "marked".into(),
            device: None,
            topic: Some(topic.clone()),
            text: Some("Fix these".into()),
            reply_to: Some("1700000000000500".into()),
            progress_item: None,
            page: None,
            attachments: pictures,
            marks,
        })
    };
    // Refused whole before anything is sent: a mark without its picture,
    // media this chat never showed, a mark past the video's end.
    assert!(send(marks.clone(), vec![picture(1, vec![1])]).is_err());
    let mut elsewhere = marks.clone();
    elsewhere[2].blob = "m-00000000000000000000000000000000".into();
    assert!(send(elsewhere, vec![picture(1, vec![1]), picture(2, vec![3])]).is_err());
    let mut late = marks.clone();
    late[1].end_ms = Some(60_000);
    assert!(send(late, vec![picture(1, vec![1]), picture(2, vec![3])]).is_err());
    assert!(app_messages(&hub).is_empty());

    let id = send(
        marks.clone(),
        vec![picture(1, vec![1]), picture(2, vec![3])],
    )
    .unwrap();
    // Two pictures are an album; the app sends it whole, so it goes at once.
    for _ in 0..6 {
        router.tick().unwrap();
    }
    let calls = harness.lock().calls.clone();
    let sent = calls
        .iter()
        .find(|(name, _)| name == "send_image")
        .unwrap_or_else(|| panic!("{calls:?} {:?}", app_messages(&hub)));
    let prompt = sent.1["text"].as_str().unwrap();
    let (video_file, photo_file) = {
        let media = hub.media();
        (media.path(&video).unwrap(), media.path(&photo).unwrap())
    };
    let duration = hub.media().meta(&video).unwrap().duration_ms.unwrap();
    assert_eq!(
        prompt,
        format!(
            "Fix these

Vendetta marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note.

Video 1 intro.mp4
- Sent from: {}
- Pinned copy: {} (what the owner saw)
- 160x90, {} ({duration} ms)
- Mark 1 at 0:00.500 (500 ms); rectangle x 0.2500-0.7500, y 0.5000-0.7500 (pixels 40,45 to 120,68); image 1. Note: \"note 1\"
- Mark 2 from 0:00.100 to 0:00.900 (100-900 ms). Note: \"note 2\"

Photo 2 plot.png
- Sent from: not recorded (a tool result or your project sandbox)
- Pinned copy: {} (what the owner saw)
- 4x2
- Mark 3 highlight over x 0.1500-0.6500, y 0.1000-0.5000 (pixels 1,0 to 3,1); image 2. Note: \"note 3\"
  Highlight path (width 0.1000): 0.2000,0.2000 0.6000,0.4000",
            video_path.display(),
            video_file.display(),
            vendetta_chat_router::testing::clock(duration),
            photo_file.display(),
        )
    );
    let images: Vec<Vec<u8>> = sent.1["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(images, [tiny_png(1), tiny_png(2)]);

    // The owner's message keeps the marks; a history copy of the prompt
    // reads back the same marks and media, and matches it.
    let messages = app_messages(&hub);
    let live = messages.iter().find(|message| message["id"] == id).unwrap();
    assert_eq!(live["kind"], "text");
    assert!(live.get("blobs").is_none());
    assert_eq!(live["marks"].as_array().unwrap().len(), 3);
    assert_eq!(live["marked"][0]["id"], video.as_str());
    assert_eq!(live["marked"][1]["id"], photo.as_str());
    let reopened = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = crate::app::App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    let entry = crate::HistoryEntry {
        source: None,
        owner: true,
        text: prompt.to_owned(),
        ts_ms: 1_700_000_000_000,
        key: 1,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    let target = reopened.lock().destination(Some(&topic)).unwrap();
    crate::Transport::show_history(&mut app, &target, &[entry]).unwrap();
    let copy = reopened
        .lock()
        .messages
        .values()
        .flatten()
        .next()
        .cloned()
        .unwrap();
    let copy = serde_json::to_value(copy).unwrap();
    assert_eq!(copy["text"], "Fix these");
    assert_eq!(copy["marked"], live["marked"]);
    assert_eq!(copy["marks"][1], live["marks"][1]);
    assert_eq!(copy["marks"][2], live["marks"][2]);
    assert!(
        copy["same"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| live["same"].as_array().unwrap().contains(key))
    );
}

#[test]
fn app_albums_go_without_waiting_for_more_members() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().native_images.insert("live-a".into());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let photo = |shade: u8| crate::app::Attachment {
        kind: crate::app::AttachmentKind::Photo,
        mime: "image/png".into(),
        bytes: tiny_png(shade),
        file_name: None,
        duration: None,
        marks: Vec::new(),
        video: None,
    };
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "album".into(),
        device: None,
        topic: Some(topic),
        text: Some("compare these".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: vec![photo(1), photo(2), photo(3)],
        marks: Vec::new(),
    })
    .unwrap();
    for _ in 0..6 {
        router.tick().unwrap();
        // However slow the ticks, the quiet wait and the deadline never pass:
        // only having every member lets the album go.
        for album in &mut router.albums {
            album.first = Instant::now() + Duration::from_secs(3600);
            album.last = album.first;
        }
    }
    let calls = harness.lock().calls.clone();
    let sent = calls
        .iter()
        .find(|(name, _)| name == "send_image")
        .unwrap_or_else(|| panic!("the album waited: {calls:?}"));
    let images: Vec<Vec<u8>> = sent.1["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(images, [tiny_png(1), tiny_png(2), tiny_png(3)]);
    assert!(sent.1["text"].as_str().unwrap().contains("compare these"));
}

#[test]
fn app_history_over_its_budget_shows_on_a_later_tick() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let mut history = Vec::new();
    for index in 0..6u8 {
        let path = directory.path().join(format!("plot-{index}.png"));
        fs::write(&path, tiny_png(index)).unwrap();
        history.push(json!({
            "owner": false,
            "text": format!("Reply {index} ![plot]({})", path.display()),
            "ts_ms": 1_700_000_000_000_i64 + i64::from(index),
            "key": u64::from(index),
            "anchor": format!("{index:016x}"),
        }));
    }
    harness.lock().transcript_history = history;
    router.tick().unwrap();
    let shown = |hub: &crate::app::Hub| {
        app_messages(hub)
            .into_iter()
            .filter(|message| message["history"] == true)
            .count()
    };
    assert_eq!(shown(&hub), 0, "the first tick copies only its budget");
    router.tick().unwrap();
    assert_eq!(harness.lock().history_reads, 1, "shown from the one read");
    assert_eq!(shown(&hub), 6);
    assert!(app_messages(&hub).iter().all(|message| {
        message["blobs"]
            .as_array()
            .is_some_and(|blobs| blobs.len() == 1)
    }));
}

/// A chat whose history read fails, as while its sandbox restarts, reads it
/// again later rather than staying without it.
#[test]
fn app_history_that_failed_to_read_shows_once_read_again() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().transcript_history = vec![json!({
        "owner": false,
        "text": "An earlier reply",
        "ts_ms": 1_700_000_000_000_i64,
        "key": 1,
        "anchor": "0000000000000001",
    })];
    harness.lock().fail_history = Some("sandbox_unreachable: sandbox's link is starting");
    router.tick().unwrap();
    let shown = |hub: &crate::app::Hub| {
        app_messages(hub)
            .into_iter()
            .filter(|message| message["history"] == true)
            .count()
    };
    let reads = harness.lock().history_reads;
    assert!(reads >= 1);
    assert_eq!(shown(&hub), 0);
    harness.lock().fail_history = None;
    router.tick().unwrap();
    assert_eq!(
        harness.lock().history_reads,
        reads,
        "it waits before reading again"
    );
    router.retry_history_now();
    router.tick().unwrap();
    assert_eq!(shown(&hub), 1, "read again, the history shows");
    let reads = harness.lock().history_reads;
    router.retry_history_now();
    router.tick().unwrap();
    assert_eq!(
        harness.lock().history_reads,
        reads,
        "shown once, it is not read again"
    );
}

/// A chat whose history read failed says so on its topic; the owner's Retry
/// reads it again at once, `retrying` meanwhile, and the history shows.
#[test]
fn app_history_that_failed_says_so_and_retry_reads_it_at_once() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    harness.lock().transcript_history = vec![json!({
        "owner": false,
        "text": "An earlier reply",
        "ts_ms": 1_700_000_000_000_i64,
        "key": 1,
        "anchor": "0000000000000001",
    })];
    harness.lock().fail_history = Some("sandbox_unreachable: sandbox's link is starting");
    router.tick().unwrap();
    let topic = |hub: &crate::app::Hub| hub.lock().snapshot_json()["topics"][0].clone();
    let id = topic(&hub)["id"].as_str().unwrap().to_owned();
    assert_eq!(topic(&hub)["history"], "failed");
    // A Retry while it still fails: read at once, failed again.
    assert!(hub.lock().retry_history(&id));
    assert_eq!(topic(&hub)["history"], "retrying");
    let reads = harness.lock().history_reads;
    router.tick().unwrap();
    assert!(
        harness.lock().history_reads > reads,
        "Retry reads it at once"
    );
    assert_eq!(topic(&hub)["history"], "failed");
    // A Retry once it can be read.
    harness.lock().fail_history = None;
    assert!(hub.lock().retry_history(&id));
    router.tick().unwrap();
    assert!(topic(&hub)["history"].is_null(), "{}", topic(&hub));
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["history"] == true),
        "the history shows"
    );
    // Nothing failed: a Retry changes nothing.
    assert!(!hub.lock().retry_history(&id));
}

struct Spoken {
    _directory: TempDir,
    harness: Arc<Mutex<Harness>>,
    hub: Arc<crate::app::Hub>,
    router: Router,
    topic: String,
    other: String,
    video: String,
    video_path: PathBuf,
    gate: Arc<AtomicBool>,
    most: Arc<std::sync::atomic::AtomicUsize>,
    threads: Arc<Mutex<HashSet<String>>>,
}

/// Two chats, the first showing a kept video, and a scripted transcriber.
fn spoken_fixture(says: &[(u16, Option<&'static str>)], waits: &[u16]) -> Spoken {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let mut other = agent("idle");
    other["id"] = json!("live-b");
    other["title"] = json!("Other");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    other["pane"] = json!("%2");
    harness.lock().agents.push(other);
    router.tick().unwrap();
    let snapshot = hub.lock().snapshot_json();
    let topic_of = |title: &str| {
        snapshot["topics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|topic| topic["title"] == title)
            .unwrap_or_else(|| panic!("{snapshot}"))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (topic, other) = (topic_of("Worker"), topic_of("Other"));
    let video_path = directory.path().join("intro.mp4");
    fs::copy(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
        &video_path,
    )
    .unwrap();
    let video = {
        let mut media = hub.media();
        let staged = crate::media_store::Store::stage_media(
            media.directory(),
            &video_path,
            vendetta_media::video::Linked::Video,
        )
        .unwrap();
        let video = media.commit(staged, Some(&topic)).unwrap();
        media
            .record_export(Some(&topic), "a1", &video_path, &video)
            .unwrap();
        video
    };
    let gate = Arc::new(AtomicBool::new(false));
    let most = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let threads = Arc::new(Mutex::new(HashSet::new()));
    router.transcriber = Some(Arc::new(Scripted {
        says: says.iter().copied().collect(),
        waits: waits.to_vec(),
        gate: gate.clone(),
        running: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        most: most.clone(),
        threads: threads.clone(),
    }));
    hub.transcription
        .store(true, std::sync::atomic::Ordering::Relaxed);
    Spoken {
        _directory: directory,
        harness,
        hub,
        router,
        topic,
        other,
        video,
        video_path,
        gate,
        most,
        threads,
    }
}

fn spoken_marks(video: &str) -> Vec<crate::app_wire::Mark> {
    vec![
        crate::app_wire::Mark {
            number: 1,
            blob: video.into(),
            note: String::new(),
            at_ms: Some(500),
            start_ms: None,
            end_ms: None,
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        },
        crate::app_wire::Mark {
            number: 2,
            blob: video.into(),
            note: "note 2".into(),
            at_ms: None,
            start_ms: Some(100),
            end_ms: Some(900),
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        },
    ]
}

fn clip(tag: u16, marks: Vec<u32>) -> crate::app::Attachment {
    crate::app::Attachment {
        kind: crate::app::AttachmentKind::Voice,
        mime: "audio/wav".into(),
        bytes: tagged_wav(tag),
        file_name: None,
        duration: Some(1),
        marks,
        video: None,
    }
}

fn send_spoken(
    spoken: &Spoken,
    text: Option<&str>,
    attachments: Vec<crate::app::Attachment>,
) -> Result<String> {
    spoken.hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "spoken".into(),
        device: None,
        topic: Some(spoken.topic.clone()),
        text: text.map(str::to_owned),
        reply_to: Some("1700000000000500".into()),
        progress_item: None,
        page: None,
        attachments,
        marks: spoken_marks(&spoken.video),
    })
}

fn sent_to(harness: &Arc<Mutex<Harness>>, agent: &str) -> Vec<String> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, args)| name == "send_message" && args["id"] == agent)
        .map(|(_, args)| args["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn owner_message(hub: &crate::app::Hub, id: &str) -> Value {
    app_messages(hub)
        .into_iter()
        .find(|message| message["id"] == id)
        .unwrap()
}

#[test]
fn app_spoken_marks_are_transcribed_off_the_router_and_reach_the_agent_whole() {
    let mut spoken = spoken_fixture(
        &[
            (1, Some("slow this down")),
            // Trimmed once, so the live and history copies say the same.
            (2, Some("make the intro calmer\n ")),
            (3, Some("move the \"logo\"")),
        ],
        &[1],
    );
    let id = send_spoken(
        &spoken,
        None,
        vec![clip(1, vec![1]), clip(2, Vec::new()), clip(3, vec![2])],
    )
    .unwrap();
    // The owner's message plays its clips now; transcripts come once it went.
    let message = owner_message(&spoken.hub, &id);
    assert_eq!(message["text"], "");
    let clips = message["spoken"].as_array().unwrap();
    assert_eq!(
        clips
            .iter()
            .map(|clip| clip["mark"].clone())
            .collect::<Vec<_>>(),
        [json!(1), Value::Null, json!(2)]
    );
    assert!(
        clips
            .iter()
            .all(|clip| clip["blob"]["mime"] == "audio/wav" && clip["transcript"].is_null())
    );
    let mut app = crate::app::App::with_hub(spoken.hub.clone(), Arc::new(AtomicBool::new(false)));
    for clip in clips {
        let blob = clip["blob"]["id"].as_str().unwrap();
        crate::Transport::download_voice(
            &mut app,
            &vendetta_media::RemoteVoice {
                id: blob.into(),
                unique_id: blob.into(),
                size: None,
                duration: 1,
            },
        )
        .unwrap();
    }
    assert!(
        message["same"].as_array().is_none_or(Vec::is_empty),
        "{message}"
    );

    // While clip 1 is slow, the router serves the other chat, and the same
    // chat's next message waits behind the marked one.
    for _ in 0..3 {
        spoken.router.tick().unwrap();
    }
    app_text(&spoken.hub, &spoken.other, "elsewhere");
    app_text(&spoken.hub, &spoken.topic, "after");
    let started = Instant::now();
    while spoken.most.load(std::sync::atomic::Ordering::SeqCst) < 2 {
        assert!(started.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..3 {
        spoken.router.tick().unwrap();
    }
    assert_eq!(sent_to(&spoken.harness, "live-b"), ["elsewhere"]);
    assert!(sent_to(&spoken.harness, "live-a").is_empty());
    assert!(owner_message(&spoken.hub, &id)["outcome"].is_null());

    spoken.gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = Instant::now();
    while sent_to(&spoken.harness, "live-a").len() < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            app_messages(&spoken.hub)
        );
        spoken.router.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Two at a time, on threads of their own.
    assert_eq!(spoken.most.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        *spoken.threads.lock(),
        HashSet::from(["spoken-transcription".to_owned()])
    );
    let sent = sent_to(&spoken.harness, "live-a");
    let (video_file, duration) = {
        let media = spoken.hub.media();
        (
            media.path(&spoken.video).unwrap(),
            media.meta(&spoken.video).unwrap().duration_ms.unwrap(),
        )
    };
    let block = format!(
        "Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. The owner's message above was spoken. Spoken notes and messages are transcriptions; read past misheard words.

Video 1 intro.mp4
- Sent from: {}
- Pinned copy: {} (what the owner saw)
- 160x90, {} ({duration} ms)
- Mark 1 at 0:00.500 (500 ms). Spoken note: \"slow this down\"
- Mark 2 from 0:00.100 to 0:00.900 (100-900 ms). Note: \"note 2\". Spoken note: \"move the \\\"logo\\\"\"",
        spoken.video_path.display(),
        video_file.display(),
        vendetta_chat_router::testing::clock(duration),
    );
    assert_eq!(sent[0], format!("make the intro calmer\n\n{block}"));
    assert_eq!(sent[1], "after");

    // The edit brings each transcript and the key the history copy shares.
    let message = owner_message(&spoken.hub, &id);
    assert_eq!(message["outcome"], "accepted");
    let transcripts: Vec<Value> = message["spoken"]
        .as_array()
        .unwrap()
        .iter()
        .map(|clip| clip["transcript"].clone())
        .collect();
    assert_eq!(
        transcripts,
        [
            json!("slow this down"),
            json!("make the intro calmer"),
            json!("move the \"logo\"")
        ]
    );
    let key = crate::marks::key(&block);
    assert!(message["same"].as_array().unwrap().contains(&json!(key)));

    // Its history copy shares that key, so the live message stands for it;
    // after a restart the copy reads the transcripts back, without audio.
    let entry = crate::HistoryEntry {
        source: None,
        owner: true,
        anchor: None,
        text: sent[0].clone(),
        ts_ms: now_ms(),
        key: 7,
        response: false,
        thinking: false,
        origin: None,
        files: Vec::new(),
    };
    let destination = spoken.hub.lock().destination(Some(&spoken.topic)).unwrap();
    crate::Transport::show_history(&mut app, &destination, std::slice::from_ref(&entry)).unwrap();
    assert!(
        !app_messages(&spoken.hub)
            .iter()
            .any(|message| message["history"] == true)
    );
    let reopened = Arc::new(crate::app::Hub::open(spoken._directory.path().to_path_buf()).unwrap());
    let mut app = crate::app::App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    crate::Transport::show_history(&mut app, &destination, &[entry]).unwrap();
    let copy = app_messages(&reopened)
        .into_iter()
        .find(|message| message["history"] == true)
        .unwrap_or_else(|| panic!("{:#?}", app_messages(&reopened)));
    assert_eq!(copy["text"], "");
    assert!(copy["same"].as_array().unwrap().contains(&json!(key)));
    assert_eq!(
        copy["spoken"],
        json!([
            {"transcript": "make the intro calmer"},
            {"mark": 1, "transcript": "slow this down"},
            {"mark": 2, "transcript": "move the \"logo\""}
        ])
    );
}

#[test]
fn app_spoken_marks_fail_whole_on_any_clip_or_the_deadline() {
    // One clip fails: nothing reaches the agent, and the owner is told which.
    let mut spoken = spoken_fixture(&[(1, Some("fine")), (2, None)], &[]);
    let id = send_spoken(
        &spoken,
        Some("Fix"),
        vec![clip(1, vec![1]), clip(2, vec![2])],
    )
    .unwrap();
    let started = Instant::now();
    while owner_message(&spoken.hub, &id)["outcome"].is_null() {
        assert!(started.elapsed() < Duration::from_secs(30));
        spoken.router.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(owner_message(&spoken.hub, &id)["outcome"], "rejected");
    assert!(sent_to(&spoken.harness, "live-a").is_empty());
    assert!(
        owner_message(&spoken.hub, &id)["reason"]
            .as_str()
            .is_some_and(|text| text.starts_with("Transcribing the spoken note of mark 2 failed")),
        "{:?}",
        app_messages(&spoken.hub)
    );

    // A clip heard only in part fails it whole: a mark never loses its note.
    let mut spoken = spoken_fixture(&[(1, Some("fine")), (2, Some("(cut) half"))], &[]);
    let id = send_spoken(
        &spoken,
        Some("Fix"),
        vec![clip(1, vec![1]), clip(2, vec![2])],
    )
    .unwrap();
    let started = Instant::now();
    while owner_message(&spoken.hub, &id)["outcome"].is_null() {
        assert!(started.elapsed() < Duration::from_secs(30));
        spoken.router.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(owner_message(&spoken.hub, &id)["outcome"], "rejected");
    assert!(sent_to(&spoken.harness, "live-a").is_empty());
    assert!(
        owner_message(&spoken.hub, &id)["reason"]
            .as_str()
            .is_some_and(|text| text.contains("longer than Vendetta transcribes"))
    );

    // Past the send's one deadline, the slow clip fails it.
    let mut spoken = spoken_fixture(&[(1, Some("slow"))], &[1]);
    spoken.router.spoken_deadline = Duration::from_millis(50);
    let id = send_spoken(&spoken, Some("Fix"), vec![clip(1, vec![1])]).unwrap();
    let started = Instant::now();
    while owner_message(&spoken.hub, &id)["outcome"].is_null() {
        assert!(started.elapsed() < Duration::from_secs(30));
        spoken.router.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(owner_message(&spoken.hub, &id)["outcome"], "rejected");
    assert!(sent_to(&spoken.harness, "live-a").is_empty());
    assert!(
        owner_message(&spoken.hub, &id)["reason"]
            .as_str()
            .is_some_and(|text| text.contains("took longer than"))
    );

    // The agent changed while its clips were heard.
    let mut spoken = spoken_fixture(&[(1, Some("fine"))], &[1]);
    let id = send_spoken(&spoken, Some("Fix"), vec![clip(1, vec![1])]).unwrap();
    for _ in 0..2 {
        spoken.router.tick().unwrap();
    }
    spoken.harness.lock().agents[0]["process_key"] = json!("process-replaced");
    spoken.gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = Instant::now();
    while owner_message(&spoken.hub, &id)["outcome"].is_null() {
        assert!(started.elapsed() < Duration::from_secs(30));
        let _ = spoken.router.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(owner_message(&spoken.hub, &id)["outcome"], "rejected");
    assert!(sent_to(&spoken.harness, "live-a").is_empty());
}

#[test]
fn app_spoken_marks_are_checked_whole_before_anything_goes() {
    let spoken = spoken_fixture(&[(1, Some("fine"))], &[]);
    let refused = |text: Option<&str>, clips: Vec<crate::app::Attachment>, why: &str| {
        let error = send_spoken(&spoken, text, clips).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    };
    refused(
        None,
        vec![clip(1, vec![1]), clip(1, vec![1])],
        "one spoken note per mark",
    );
    refused(None, vec![clip(1, vec![3])], "does not have");
    refused(None, vec![clip(1, vec![1, 2])], "belongs to one mark");
    refused(Some("typed"), vec![clip(1, Vec::new())], "in place of text");
    refused(
        None,
        vec![clip(1, Vec::new()), clip(1, Vec::new())],
        "one spoken message",
    );
    let mut silent = clip(1, vec![1]);
    silent.duration = None;
    refused(None, vec![silent], "no measured length");
    // The measured total may run the grace past the limit, never more.
    let limit = spoken
        .hub
        .voice_max_seconds
        .load(std::sync::atomic::Ordering::Relaxed);
    let mut long = clip(1, vec![1]);
    long.duration = Some(limit + crate::spoken::GRACE_SECONDS);
    refused(
        None,
        vec![long, clip(1, vec![2])],
        "one send takes at most 15:00",
    );
    spoken
        .hub
        .voice_max_seconds
        .store(60, std::sync::atomic::Ordering::Relaxed);
    let mut over = clip(1, vec![1]);
    over.duration = Some(66);
    refused(None, vec![over], "runs 1:06; one send takes at most 1:00");
    // A clip measured past what Vendetta transcribes is refused, whatever the limit.
    spoken
        .hub
        .voice_max_seconds
        .store(1800, std::sync::atomic::Ordering::Relaxed);
    let mut endless = clip(1, vec![1]);
    endless.duration = Some(vendetta_transcription::MAX_AUDIO_SECONDS + 1);
    refused(None, vec![endless], "runs past 30:00");
    spoken
        .hub
        .voice_max_seconds
        .store(limit, std::sync::atomic::Ordering::Relaxed);
    spoken
        .hub
        .transcription
        .store(false, std::sync::atomic::Ordering::Relaxed);
    refused(None, vec![clip(1, vec![1])], "need [transcription]");
    assert!(app_messages(&spoken.hub).is_empty());
    spoken
        .hub
        .transcription
        .store(true, std::sync::atomic::Ordering::Relaxed);
    // One clip per mark, the message spoken, and no pictures: fine.
    send_spoken(
        &spoken,
        None,
        vec![clip(1, vec![1]), clip(1, vec![2]), clip(1, Vec::new())],
    )
    .unwrap();
}

#[test]
fn app_reply_audio_comes_in_link_order_and_sounds_once() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(32);
    hub.lock().push = vec![sender];
    let files = tempfile::tempdir().unwrap();
    let fixtures = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/media");
    let copy = |from: &str, to: &str| {
        let path = files.path().join(to);
        std::fs::copy(fixtures.join(from), &path).unwrap();
        path.display().to_string()
    };
    let (soft, hard, intro, alac) = (
        // Under the tests' 10 kB bound for a reply's media together.
        copy("tiny.m4a", "whoosh-1.m4a"),
        copy("tiny.mp3", "whoosh-2.mp3"),
        copy("tiny.mp4", "intro.mp4"),
        copy("tiny.opus", "whoosh-3.m4a"),
    );
    let text = format!(
        "Samples: [soft]({soft}) [intro]({intro}) [whoosh-2.mp3]({hard}) [x]({alac}) [ogg](/x/a.ogg)"
    );
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &text)], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let shown: Vec<(String, String, String)> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "agent")
        .map(|message| {
            (
                message["kind"].as_str().unwrap().to_owned(),
                message["text"].as_str().unwrap().to_owned(),
                message["blobs"][0]["file_name"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            )
        })
        .collect();
    let own =
        |kind: &str, text: &str, name: &str| (kind.to_owned(), text.to_owned(), name.to_owned());
    assert_eq!(shown.len(), 5, "{shown:?}");
    assert_eq!(
        shown[1],
        own(
            "text",
            "Audio whoosh-3.m4a was not attached: not AAC M4A, MP3, PCM WAV, or FLAC.",
            ""
        )
    );
    assert_eq!(
        shown[2..],
        [
            own("audio", "soft", "whoosh-1.m4a"),
            own("video", "", "intro.mp4"),
            own("audio", "", "whoosh-2.mp3"),
        ]
    );
    let bodies: Vec<String> = receiver.try_iter().map(|notice| notice.body).collect();
    assert_eq!(
        bodies
            .iter()
            .filter(|body| body.starts_with("Audio ") && !body.contains("not attached"))
            .collect::<Vec<_>>(),
        ["Audio whoosh-1.m4a"]
    );

    // Twenty-one audio links attach none, and say so; videos still go.
    let many: String = (0..21).map(|i| format!("[s](/x/{i}.wav) ")).collect();
    harness.lock().batches.insert(
        Some("next".into()),
        batch(
            "after",
            &[("m2", &format!("{many} [intro]({intro})"))],
            false,
        ),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let all = app_messages(&hub);
    let last = &all[all.len() - 3..];
    let kinds: Vec<&str> = last
        .iter()
        .map(|message| message["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "text", "video"], "{last:?}");
    assert_eq!(
        last[1]["text"],
        "This reply links more than twenty audio files; none were attached."
    );
}

#[test]
fn app_reply_tracks_go_with_their_video_on_its_blob() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let files = tempfile::tempdir().unwrap();
    let fixtures = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/media");
    let copy = |from: &str, to: &str| {
        let path = files.path().join(to);
        std::fs::copy(fixtures.join(from), &path).unwrap();
        path.display().to_string()
    };
    let intro = copy("tiny.mp4", "intro.mp4");
    let narration = copy("tiny.narration.srt", "intro.narration.srt");
    let onscreen = copy("tiny.onscreen.vtt", "intro.onscreen.vtt");
    let outro_srt = copy("tiny.narration.srt", "outro.srt");
    let broken = files.path().join("intro.bg.srt");
    std::fs::write(&broken, "1\n00:00:02,000 --> 00:00:01,000\nBackwards\n").unwrap();
    let missing = files.path().join("outro.mp4").display().to_string();
    let text = format!(
        "Cut: [intro]({intro}) [outro]({missing}) [narration]({narration}) \
         [On screen]({onscreen}) [o]({outro_srt}) [bg]({})",
        broken.display()
    );
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &text)], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let messages: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "agent")
        .collect();
    let video = messages
        .iter()
        .find(|message| message["kind"] == "video")
        .expect("the video");
    let tracks = &video["blobs"][0]["subtitles"];
    let summary: Vec<(String, String, String, Option<String>, u64)> = tracks
        .as_array()
        .unwrap()
        .iter()
        .map(|track| {
            assert!(crate::media_store::is_pinned(track["id"].as_str().unwrap()));
            (
                track["file_name"].as_str().unwrap().into(),
                track["role"].as_str().unwrap().into(),
                track["label"].as_str().unwrap().into(),
                track["language"].as_str().map(str::to_owned),
                track["cues"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "intro.narration.srt".into(),
                "narration".into(),
                "Narration".into(),
                None,
                3
            ),
            (
                "intro.onscreen.vtt".into(),
                "onscreen".into(),
                "On screen".into(),
                None,
                3
            ),
        ]
    );
    let notes = messages
        .iter()
        .find(|message| {
            message["text"]
                .as_str()
                .unwrap()
                .contains("were not attached")
        })
        .expect("the lines")["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        notes.contains("Video outro.mp4 was not attached: the file could not be read."),
        "{notes}"
    );
    assert!(
        notes.contains("Subtitles outro.srt were not attached: its video was not attached."),
        "{notes}"
    );
    assert!(
        notes.contains("Subtitles intro.bg.srt were not attached: cue 1 is not valid (its times, order, or text)."),
        "{notes}"
    );

    // A video takes six tracks; the seventh stays a link.
    let seven: String = ["aa", "ab", "ac", "ad", "ae", "af", "ag"]
        .iter()
        .map(|part| {
            format!(
                "[t]({}) ",
                copy("tiny.narration.srt", &format!("intro.{part}.srt"))
            )
        })
        .collect();
    harness.lock().batches.insert(
        Some("next".into()),
        batch(
            "after",
            &[("m2", &format!("Again: [intro]({intro}) {seven}"))],
            false,
        ),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let all = app_messages(&hub);
    let video = all
        .iter()
        .rev()
        .find(|message| message["kind"] == "video")
        .unwrap();
    assert_eq!(video["blobs"][0]["subtitles"].as_array().unwrap().len(), 6);
    assert!(all.iter().any(|message| message["text"]
        == "Subtitles intro.ag.srt were not attached: intro.mp4 already has 6 subtitle tracks."));
}

#[test]
fn app_reply_attaches_remote_documents_and_distinguishes_refusal_names() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    {
        let mut h = harness.lock();
        h.agents[0]["worker"] = json!({"id": "57d7de7dc0f986f4", "name": "mac"});
    }
    router.tick().unwrap();
    let first_path = "/remote/proxy-handover/docs/protocol.md";
    let second_path = "/remote/proxy-handover/website/docs/src/content/docs/building/protocol.md";
    let missing_a = "/remote/a/notes.md";
    let missing_b = "/remote/b/notes.md";
    let first_bytes = "# Protocol\n".repeat(24_000).into_bytes();
    let second_bytes = "# Building Protocol\n".repeat(13_500).into_bytes();
    let text = format!(
        "See [docs](file://{first_path}), [building](file://{second_path}), \
         [n1]({missing_a}), [n2]({missing_b}), and [n1 again]({missing_a})."
    );
    {
        let mut h = harness.lock();
        h.remote_files
            .insert(first_path.into(), first_bytes.clone());
        h.remote_files
            .insert(second_path.into(), second_bytes.clone());
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", &text)], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let shown: Vec<(String, String, Option<String>)> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "agent")
        .map(|message| {
            (
                message["kind"].as_str().unwrap().to_owned(),
                message["text"].as_str().unwrap().to_owned(),
                message["blobs"]
                    .as_array()
                    .and_then(|blobs| blobs.first())
                    .and_then(|blob| blob["file_name"].as_str())
                    .map(str::to_owned),
            )
        })
        .collect();
    let docs: Vec<_> = shown
        .iter()
        .filter(|(kind, ..)| kind == "document")
        .collect();
    assert_eq!(docs.len(), 2, "{shown:?}");
    assert_eq!(docs[0].1, "docs");
    assert_eq!(docs[0].2.as_deref(), Some("protocol.md"));
    assert_eq!(docs[1].1, "building");
    assert_eq!(docs[1].2.as_deref(), Some("protocol.md"));
    let notes = shown
        .iter()
        .find(|(kind, text, _)| kind == "text" && text.contains("was not attached"))
        .map(|(_, text, _)| text.as_str())
        .unwrap_or_else(|| panic!("expected refusal note in {shown:?}"));
    assert!(
        notes.contains("File a/notes.md was not attached: the file could not be read."),
        "{notes}"
    );
    assert!(
        notes.contains("File b/notes.md was not attached: the file could not be read."),
        "{notes}"
    );
    assert_eq!(notes.matches("a/notes.md").count(), 1, "{notes}");
}

#[test]
fn app_chat_leaves_out_notices_that_only_report_state() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let before = app_messages(&hub).len();
    // Resumed: the chat's state already shows it live again.
    router.state.topics[0].closed = true;
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    // A question only its terminal can answer: the state shows it.
    harness.lock().agents[0]["state"] = json!("input");
    harness.lock().agents[0]["question_pending"] = json!(true);
    router.tick().unwrap();
    assert!(router.state.topics[0].question_pending);
    // Unknown, once past its grace.
    harness.lock().agents = vec![agent("unknown")];
    let _ = router.tick();
    let key = router.unknown_since.keys().next().unwrap().clone();
    router
        .unknown_since
        .insert(key, Instant::now() - UNKNOWN_GRACE);
    let _ = router.tick();
    let messages = app_messages(&hub);
    assert_eq!(messages.len(), before, "{:?}", &messages[before..]);
}

#[test]
fn an_exited_chat_shows_its_history_after_a_restart() {
    let (directory, harness, _hub, mut router) = app_fixture("idle");
    harness.lock().transcript_history = vec![
        json!({"owner":true,"text":"Plan the week","ts_ms":1_700_000_000_000_i64,"key":7}),
        json!({"owner":false,"text":"Here is the plan","ts_ms":1_700_000_001_000_i64,"key":8}),
    ];
    router.tick().unwrap();
    assert_eq!(harness.lock().history_reads, 1);
    let live = harness.lock().agents[0].clone();
    drop(router);
    // The worker restarts: its chats' messages are gone, the conversation exited.
    {
        let mut harness = harness.lock();
        harness.agents.clear();
        harness.history = vec![
            json!({"id": "history-a", "conversation_key": live["conversation_key"],
            "process_key": live["process_key"], "provider": live["provider"], "exited": true,
            "cwd": "/tmp"}),
        ];
        harness.calls.clear();
    }
    let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let transport = Box::new(crate::app::App::with_hub(hub.clone(), stop.clone()));
    let mut router = open_with(
        directory.path().join(super::ROUTER_STATE),
        harness.clone(),
        false,
        stop,
        transport,
    );
    assert!(app_messages(&hub).is_empty());
    router.tick().unwrap();
    router.tick().unwrap();
    let reads: Vec<_> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "read_agent_history")
        .map(|(_, args)| args.clone())
        .collect();
    // Read once, by its history entry, with thinking as live history is.
    assert_eq!(
        reads,
        [json!({"id":"history-a","responses":true,"reasoning":true})]
    );
    let texts: Vec<_> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["history"] == true)
        .map(|message| message["text"].clone())
        .collect();
    assert_eq!(texts, [json!("Plan the week"), json!("Here is the plan")]);
}

/// A fixture directory, harness, hub, router, its event inbox, and the chat
/// its rotation reaches last.
type ManyChats = (
    TempDir,
    Arc<Mutex<Harness>>,
    Arc<crate::app::Hub>,
    Router,
    Arc<crate::inbox::Inbox>,
    usize,
);

/// An app router with 31 chats under an event inbox, ticked until each has
/// synced, and the chat its rotation reaches last.
fn many_app_chats() -> ManyChats {
    let (directory, harness, hub, mut router) = app_fixture("running");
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
    (directory, harness, hub, router, inbox, far)
}

/// The far chat's agent opens a two-question menu, as Claude's AskUserQuestion
/// does: its listing reads input with a question, and nothing more is written
/// to its transcript.
fn open_two_questions(
    harness: &Arc<Mutex<Harness>>,
    router: &Router,
    far: usize,
) -> (String, String) {
    let key = router.state.topics[far].conversation_key.clone();
    let mut harness = harness.lock();
    let agent = harness
        .agents
        .iter_mut()
        .find(|agent| agent["conversation_key"] == key.as_str())
        .unwrap();
    agent["state"] = json!("input");
    agent["question_pending"] = json!(true);
    let id = agent["id"].as_str().unwrap().to_owned();
    harness.questions.insert(id.clone(), json!({
        "id": "0123456789abcdef0123456789abcdef",
        "questions": [
            {"id": "0", "header": "Events", "question": "Who hears about it?",
                "options": [{"label": "Every manager (Recommended)", "description": "Each gets it."},
                            {"label": "One lead manager", "description": "The first one gets it."}],
                "custom": true},
            {"id": "1", "header": "Display", "question": "Where is it shown?",
                "options": [{"label": "Under each manager", "description": "In every team."},
                            {"label": "Under one", "description": "Listed once."}],
                "custom": true},
        ],
    }));
    let topic = match &router.state.topics[far].destination {
        Some(destination) => destination.thread.clone().unwrap(),
        None => panic!("unbound chat"),
    };
    (id, topic)
}

fn question_cards(hub: &crate::app::Hub, topic: &str) -> Vec<Value> {
    app_messages(hub)
        .into_iter()
        .filter(|message| message["topic"] == topic && message.get("question").is_some())
        .collect()
}

#[test]
fn a_question_shows_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, hub, mut router, inbox, far) = many_app_chats();
    let (_, topic) = open_two_questions(&harness, &router, far);
    harness.lock().question_call = Some("k0123456789ab".into());
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    let cards = question_cards(&hub, &topic);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["call"], "k0123456789ab");
    assert_eq!(
        (
            cards[0]["question"]["step"].clone(),
            cards[0]["question"]["steps"].clone()
        ),
        (json!(1), json!(2))
    );
    let shown: crate::app_wire::Message = serde_json::from_value(cards[0].clone()).unwrap();
    assert_eq!(
        shown.question.unwrap().options[0].detail.as_deref(),
        Some("Each gets it.")
    );
    assert!(
        router.state.topics[far].name.starts_with('?'),
        "{}",
        router.state.topics[far].name
    );
    for _ in 0..8 {
        router.tick().unwrap();
    }
    assert_eq!(question_cards(&hub, &topic).len(), 1, "shown once");
}

/// The app's state of the chat whose id is `topic`.
fn topic_state(hub: &crate::app::Hub, topic: &str) -> Value {
    let snapshot = hub.lock().snapshot_json();
    let topics = snapshot["topics"].as_array().unwrap();
    topics.iter().find(|shown| shown["id"] == topic).unwrap()["state"].clone()
}

#[test]
fn an_approval_answered_in_the_app_ends_at_the_next_tick_however_many_chats_there_are() {
    for (label, after) in [
        ("Allow once", "running"),
        ("Deny", "running"),
        ("Allow once", "unknown"),
    ] {
        let (_directory, harness, hub, mut router, inbox, far) = many_app_chats();
        let key = router.state.topics[far].conversation_key.clone();
        let topic = router.state.topics[far]
            .destination
            .clone()
            .unwrap()
            .thread
            .unwrap();
        let set_state = |state: &str| {
            let mut harness = harness.lock();
            let agent = harness
                .agents
                .iter_mut()
                .find(|agent| agent["conversation_key"] == key.as_str())
                .unwrap();
            agent["state"] = json!(state);
        };
        set_state("approval");
        harness.lock().approvals = vec![json!({"id": "a".repeat(32), "tool": "Bash",
            "input": {"command": "git push"}, "reason": null})];
        inbox.push(vendetta_protocol::Event::Agents);
        router.tick().unwrap();
        assert_eq!(topic_state(&hub, &topic), "approval");
        assert!(app_press(&hub, &topic, label));
        router.tick().unwrap();
        // The agent goes on with its turn; one that cannot tell yet reads unknown.
        set_state(after);
        inbox.push(vendetta_protocol::Event::Agents);
        router.tick().unwrap();
        assert_ne!(
            topic_state(&hub, &topic),
            "approval",
            "{label} then {after}"
        );
    }
}

#[test]
fn messages_sent_during_a_question_wait_for_it_beside_its_one_card() {
    let (_directory, harness, hub, mut router, inbox, far) = many_app_chats();
    let (agent, topic) = open_two_questions(&harness, &router, far);
    harness.lock().native_images.insert(agent);
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 0, 0, 255]).unwrap();
    }
    let send = |client: &str, text: Option<&str>, photo: bool| {
        hub.submit(crate::app::OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: client.into(),
            device: None,
            topic: Some(topic.clone()),
            text: text.map(Into::into),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: photo
                .then(|| crate::app::Attachment {
                    kind: crate::app::AttachmentKind::Photo,
                    mime: "image/png".into(),
                    bytes: png.clone(),
                    file_name: None,
                    duration: None,
                    marks: Vec::new(),
                    video: None,
                })
                .into_iter()
                .collect(),
            marks: Vec::new(),
        })
        .unwrap()
    };
    let reached = |harness: &Arc<Mutex<Harness>>| {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_image" || name == "send_message")
            .count()
    };
    // The owner's text comes before any tick has seen the question: it
    // waits, and the question shows its card once.
    let first = send("first", Some("i had to reload the page"), false);
    router.tick().unwrap();
    inbox.push(vendetta_protocol::Event::Agents);
    for _ in 0..8 {
        router.tick().unwrap();
    }
    // A photo sent while the card shows waits too, behind the text.
    let second = send("second", None, true);
    router.tick().unwrap();
    assert_eq!(
        question_cards(&hub, &topic).len(),
        1,
        "{:?}",
        app_messages(&hub)
    );
    let owner = |id: &str| {
        app_messages(&hub)
            .into_iter()
            .find(|message| message["id"] == id)
            .unwrap()
    };
    for id in [&first, &second] {
        let message = owner(id);
        assert_eq!(message["receipt"], "waiting", "{message}");
        assert_ne!(message["outcome"], "rejected", "{message}");
    }
    assert_eq!(
        reached(&harness),
        0,
        "a message reached the agent mid-question"
    );
    // Answered in the terminal: both go, in order.
    {
        let mut harness = harness.lock();
        harness.questions.clear();
        for agent in &mut harness.agents {
            agent["question_pending"] = json!(false);
        }
    }
    inbox.push(vendetta_protocol::Event::Agents);
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let calls: Vec<String> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image" || name == "send_message")
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(calls, ["send_message", "send_image"]);
    assert_eq!(owner(&first)["outcome"], "accepted");
}

#[test]
fn a_question_one_step_saw_first_is_still_shown_by_its_chat() {
    let (_directory, harness, hub, mut router, inbox, far) = many_app_chats();
    let (_, topic) = open_two_questions(&harness, &router, far);
    // A control's own check sees it before the chat's sync does.
    let agent = router
        .target(&router.state.topics[far].conversation_key.clone(), false)
        .unwrap();
    assert!(router.sync_question(far, &agent, false).unwrap());
    assert!(question_cards(&hub, &topic).is_empty());
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(
        question_cards(&hub, &topic).len(),
        1,
        "{:?}",
        app_messages(&hub)
    );
}

#[test]
fn app_page_marks_reach_the_agent_as_their_block_and_show_on_the_message() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let page: vendetta_kit::ui::Page = serde_json::from_value(json!({"root": "f", "nodes": {
        "f": {"kind": "diff_file", "mark": {"item": "change c-1 r1 · a.rs"}}}}))
    .unwrap();
    let marks = [crate::app_wire::PageMark {
        number: 1,
        plugin: "diff".into(),
        page: "change-c1-r1".into(),
        node: "f".into(),
        line: None,
        end_line: None,
        note: "Split this".into(),
    }];
    let resolved = crate::page_marks::resolve(&marks, |_, _| Ok(page.clone())).unwrap();
    let refused = hub.submit(crate::app::OwnerInput {
        page_marks: Some(resolved.clone()),
        preamble: None,
        postscript: None,
        client_id: "paged-reply".into(),
        device: None,
        topic: Some(topic.clone()),
        text: Some("Look".into()),
        reply_to: Some("1".into()),
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    });
    assert!(refused.unwrap_err().to_string().contains("text alone"));
    hub.submit(crate::app::OwnerInput {
        page_marks: Some(resolved.clone()),
        preamble: None,
        postscript: None,
        client_id: "paged".into(),
        device: None,
        topic: Some(topic),
        text: Some("Look".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap();
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let calls = harness.lock().calls.clone();
    let send = calls
        .iter()
        .find(|(name, _)| name == "send_message")
        .expect("the prompt went");
    let text = send.1["text"].as_str().unwrap();
    assert!(text.starts_with("Look\n\nVendetta page marks: "), "{text}");
    assert!(text.ends_with("- Note: \"Split this\""), "{text}");
    let messages = app_messages(&hub);
    let owner = messages
        .iter()
        .find(|message| message["client_id"] == "paged")
        .unwrap();
    assert_eq!(owner["text"], "Look");
    assert_eq!(owner["page_marks"][0]["item"], "change c-1 r1 · a.rs");
    assert_eq!(owner["page_marks"][0]["note"], "Split this");
    assert!(
        owner["same"]
            .as_array()
            .unwrap()
            .contains(&json!(crate::page_marks::key(&resolved.block)))
    );
}

fn secret_request(id: &str, save: bool) -> Value {
    let mut request = json!({
        "id": id, "access": if save { "save" } else { "read" },
        "at_ms": 0, "expires_ms": 4_000_000_000_000_u64,
        "requester": {"kind": "agent", "conversation_key": "conversation-a", "title": "Release",
                      "provider": "omp", "project": "project"},
        "reason": "publish\u{202E} v1.2\nAllowed.", "command": "gh release create v1.2",
        "scopes": ["session", "once", "project"],
    });
    if save {
        request["save"] = json!({"provider": "Proton Pass", "scheme": "pass",
            "vault": {"id": "v1", "name": "Agents"}, "title": "Cloudflare deploy",
            "fields": ["password"],
            "vaults": [{"id": "v1", "name": "Agents"}, {"id": "v2", "name": "Work"}]});
    } else {
        request["items"] = json!([{"reference": "pass://Agents/GitHub PAT/password",
            "provider": "Proton Pass", "vault": "Agents", "title": "GitHub PAT",
            "kind": "login", "field": "password"}]);
    }
    request
}

fn secret_cards(hub: &crate::app::Hub) -> Vec<Value> {
    app_messages(hub)
        .into_iter()
        .filter(|message| message.get("secret").is_some())
        .collect()
}

fn secrets_changed() -> vendetta_protocol::Event {
    vendetta_protocol::Event::Secrets {
        changed: vec![vendetta_protocol::secrets::Changed::Requests],
    }
}

#[test]
fn app_secret_cards_ask_in_the_agents_chat_and_answer_once() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    assert_eq!(app_topic(&hub)["muted"], true);

    harness.lock().secret_requests = vec![secret_request("r1", false)];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card["topic"], topic);
    let text = card["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "Agent “Release” (omp, project) asks for a secret\nGitHub PAT · password · Agents · Proton Pass\n\
             Reason, in the agent's words: publish v1.2 Allowed.\n\
             Command, in the agent's words: gh release create v1.2\nExpires in "
        ),
        "{text}"
    );
    assert_eq!(card["secret"]["reason"], "publish v1.2 Allowed.");
    assert_eq!(card["secret"]["requester"]["name"], "Release");
    let labels: Vec<&str> = card["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .map(|button| button["text"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["This session", "Once", "Project, 8 h", "Deny"]);
    // A muted chat's card still pushes, naming only who asks and for what.
    let pushes: Vec<crate::apns::Notice> = receiver.try_iter().collect();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].body, "Agent “Release” asks for GitHub PAT");

    // Shown once, however often the worker says requests changed.
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(secret_cards(&hub).len(), 1);

    assert!(app_press(&hub, &topic, "This session"));
    router.tick().unwrap();
    let decisions = harness.lock().secret_decisions.clone();
    assert_eq!(
        decisions,
        [json!({"request": "r1", "allow": true, "scope": "session"})]
    );
    let settled = &secret_cards(&hub)[0];
    assert_eq!(
        settled["secret"]["decision"],
        json!({"state": "allowed", "scope": "session"})
    );
    assert!(settled.get("buttons").is_none());
    assert!(settled["secret"].get("command").is_none());
    assert!(!settled["text"].as_str().unwrap().contains("gh release"));
    assert!(
        settled["text"]
            .as_str()
            .unwrap()
            .ends_with("\nAllowed for this session.")
    );
    // A press on the settled card decides nothing again.
    assert!(!app_press(&hub, &topic, "Once"));
    router.tick().unwrap();
    assert_eq!(harness.lock().secret_decisions.len(), 1);
}

#[test]
fn app_secret_saves_go_to_the_vault_the_presser_saw() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    harness.lock().secret_requests = vec![secret_request("r2", true)];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let card = secret_cards(&hub).remove(0);
    assert_eq!(
        card["secret"]["save"]["vaults"],
        json!([{"id": "v1", "name": "Agents"}, {"id": "v2", "name": "Work"}])
    );
    let id = card["id"].as_str().unwrap();
    let once = card["secret"]["choices"][1]["data"].as_str().unwrap();
    // A save's choice names the vault, one the card offers.
    assert!(
        hub.press(7, Some(topic.clone()), id, once, None, None)
            .is_err()
    );
    assert!(
        hub.press(7, Some(topic.clone()), id, once, Some("v9"), None)
            .is_err()
    );
    hub.press(7, Some(topic.clone()), id, once, Some("v2"), None)
        .unwrap();
    router.tick().unwrap();
    assert_eq!(
        harness.lock().secret_decisions,
        [json!({"request": "r2", "allow": true, "scope": "once", "vault": "v2"})]
    );
    let settled = secret_cards(&hub).remove(0);
    assert_eq!(
        settled["secret"]["decision"],
        json!({"state": "allowed", "scope": "once", "vault": "Work"})
    );
}

#[test]
fn app_secret_asks_take_the_typed_value_with_their_choice_alone() {
    let (directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let mut ask = secret_request("r6", false);
    ask["access"] = json!("ask");
    ask["items"] = json!([]);
    ask["scopes"] = json!(["once"]);
    ask["ask"] = json!({"label": "GitHub 2FA code"});
    let mut confirm = secret_request("r7", false);
    confirm["access"] = json!("confirm");
    confirm["items"] = json!([]);
    confirm["scopes"] = json!(["once"]);
    confirm["confirm"] = json!({"title": "config's secrets", "hash": "h", "changes": [
        {"title": "pass://Builds", "detail": "Agents see this vault"}]});
    harness.lock().secret_requests = vec![ask, confirm];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(cards.len(), 2);
    let card = &cards[0];
    assert_eq!(card["secret"]["access"], "ask");
    assert_eq!(card["secret"]["ask"], json!({"label": "GitHub 2FA code"}));
    let labels: Vec<&str> = card["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .map(|button| button["text"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Send", "Deny"]);
    assert_eq!(
        cards[1]["secret"]["confirm"]["changes"][0]["title"],
        "pass://Builds"
    );
    assert_eq!(cards[1]["secret"]["choices"][0]["label"], "Confirm");
    let pushes: Vec<crate::apns::Notice> = receiver.try_iter().collect();
    assert_eq!(
        pushes[0].body,
        "Agent “Release” asks you for “GitHub 2FA code”"
    );
    assert_eq!(
        pushes[1].body,
        "Agent “Release” asks you to confirm config's secrets"
    );
    let id = card["id"].as_str().unwrap();
    let send = card["secret"]["choices"][0]["data"].as_str().unwrap();
    let deny = card["secret"]["deny"].as_str().unwrap();
    let typed = || {
        Some(vendetta_chat_router::app_wire::SecretText(
            "fixture-code-4821".into(),
        ))
    };
    // Send takes what was typed; nothing else does.
    assert!(
        hub.press(7, Some(topic.clone()), id, send, None, None)
            .is_err()
    );
    assert!(
        hub.press(7, Some(topic.clone()), id, deny, None, typed())
            .is_err()
    );
    hub.press(7, Some(topic.clone()), id, send, None, typed())
        .unwrap();
    router.tick().unwrap();
    assert_eq!(
        harness.lock().secret_decisions,
        [json!({"request": "r6", "allow": true, "scope": "once", "value": "fixture-code-4821"})]
    );
    let settled = &secret_cards(&hub)[0];
    assert_eq!(
        settled["secret"]["decision"],
        json!({"state": "allowed", "scope": "once"})
    );
    assert!(settled["text"].as_str().unwrap().ends_with("\nSent."));
    // The value is in no message and nothing the plugin or router keeps.
    assert!(
        !serde_json::to_string(&app_messages(&hub))
            .unwrap()
            .contains("fixture-code")
    );
    for entry in walk(directory.path()) {
        let bytes = std::fs::read(&entry).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&bytes).contains("fixture-code"),
            "{}",
            entry.display()
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[test]
fn app_secret_cards_settle_when_the_request_ends_elsewhere() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    harness.lock().secret_requests = vec![secret_request("r3", false), secret_request("r4", false)];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(secret_cards(&hub).len(), 2);
    // Allowed in a terminal: a grant names the request. The other is gone undecided.
    harness.lock().secret_requests.clear();
    harness.lock().secret_grants = vec![json!({
        "id": "g1", "subject": {"kind": "conversation", "key": "conversation-a"},
        "access": "read", "scope": "project", "items": [], "created_ms": 0, "request": "r3"})];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(
        cards[0]["secret"]["decision"],
        json!({"state": "allowed", "scope": "project"})
    );
    assert_eq!(cards[1]["secret"]["decision"], json!({"state": "closed"}));
    assert!(cards.iter().all(|card| card.get("buttons").is_none()));
    assert!(harness.lock().secret_decisions.is_empty());

    // Approvals turned off at the worker: no card, nothing breaks.
    harness.lock().secret_approvals_off = true;
    harness.lock().secret_requests = vec![secret_request("r5", false)];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(secret_cards(&hub).len(), 2);
}

/// A worker that misses a read, or takes a decision and says nothing, reports no
/// change once it answers again: it is asked again after a while, not before.
#[test]
fn a_worker_that_missed_a_read_is_asked_again_with_nothing_reported() {
    const WORKER: &str = "00112233aabbccdd";
    let instance = vendetta_instance::Instance::new("secrets retry");
    let _entered = instance.enter();
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    let retry = |ms: &str| instance.set_var("VENDETTA_TEST_SECRETS_RETRY_MS", ms);
    let reads = || harness.lock().secret_reads.len();
    retry("600000");
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let first = reads();
    let id = vendetta_protocol::worker_prompt(WORKER, "r-0011223344556677");
    harness.lock().secret_requests = vec![secret_request(&id, false)];
    harness.lock().secrets_unanswered.clear();
    router.tick().unwrap();
    assert_eq!(reads(), first, "asked again before its time");
    assert!(secret_cards(&hub).is_empty());

    // A change is read at once, whatever waits; it still does not answer.
    harness.lock().secret_requests.clear();
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    retry("0");
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(reads(), first + 1);
    // Its time is up: read again with nothing reported, and its card shows.
    harness.lock().secret_requests = vec![secret_request(&id, false)];
    harness.lock().secrets_unanswered.clear();
    router.tick().unwrap();
    assert_eq!(secret_cards(&hub).len(), 1);
    let whole = reads();
    router.tick().unwrap();
    assert_eq!(reads(), whole, "every worker answered");

    // It may have decided, and answers no read just after.
    harness.lock().refuse_secret_decide =
        Some("worker_uncertain: the link ended; it may have been decided".into());
    assert!(app_press(&hub, &topic, "Once"));
    router.tick().unwrap();
    assert!(secret_cards(&hub)[0].get("buttons").is_none());
    let open = std::mem::take(&mut harness.lock().secret_requests);
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    router.tick().unwrap();
    assert_eq!(secret_cards(&hub).len(), 1);
    // Open there still, its request has a card again.
    harness.lock().secret_requests = open;
    harness.lock().secrets_unanswered.clear();
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(cards.len(), 2);
    assert!(cards[1].get("buttons").is_some(), "{}", cards[1]);
}

/// A worker that is not linked was asked nothing: no read follows until its link's
/// event.
#[test]
fn a_worker_that_is_not_linked_is_read_again_only_when_something_is_reported() {
    const WORKER: &str = "00112233aabbccdd";
    let instance = vendetta_instance::Instance::new("secrets unlinked");
    let _entered = instance.enter();
    instance.set_var("VENDETTA_TEST_SECRETS_RETRY_MS", "0");
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    harness.lock().secrets_unlinked = true;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().secret_reads.len(), 1);

    let id = vendetta_protocol::worker_prompt(WORKER, "r-0011223344556677");
    harness.lock().secret_requests = vec![secret_request(&id, false)];
    harness.lock().secrets_unanswered.clear();
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(harness.lock().secret_reads.len(), 2);
    assert_eq!(secret_cards(&hub).len(), 1);
}

/// What cannot be sealed to the agent's worker stays here: its card waits, and
/// the owner is told why.
#[test]
fn an_answer_that_cannot_be_sealed_leaves_its_card_and_says_why() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let id = vendetta_protocol::worker_prompt("00112233aabbccdd", "r-0011223344556677");
    harness.lock().secret_requests = vec![secret_request(&id, false)];
    harness.lock().refuse_secret_decide =
        Some("secrets_unsealed: its worker has no key to seal what you type to".into());
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert!(app_press(&hub, &topic, "Once"));
    router.tick().unwrap();
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(cards.len(), 1);
    assert!(cards[0].get("buttons").is_some(), "{}", cards[0]);
    assert!(cards[0]["secret"]["decision"].is_null(), "{}", cards[0]);
    let told: Vec<Value> = std::mem::take(&mut hub.lock().direct)
        .into_iter()
        .map(|direct| direct.payload)
        .collect();
    let why = "Nothing was sent: its worker has no key to seal what you type to.";
    assert!(told.iter().any(|toast| toast["text"] == why), "{told:?}");
}

#[test]
fn a_workers_own_card_waits_in_the_root_chat_and_a_press_decides_for_whom_it_named() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    let raised = |others: &[&str]| {
        let requests: Vec<String> = others.iter().map(|name| format!("{name}-own")).collect();
        let others: Vec<(&str, &str)> = (others.iter().copied())
            .zip(requests.iter().map(String::as_str))
            .collect();
        own_card(&others)
    };
    let reread = |router: &mut Router| {
        inbox.push(secrets_changed());
        router.tick().unwrap();
        secret_cards(&hub)
    };
    harness.lock().secret_requests = vec![raised(&[])];
    let first = reread(&mut router);
    assert_eq!(first.len(), 1);
    assert!(first[0].get("topic").is_none(), "{}", first[0]);
    assert_eq!(first[0]["secret"]["requester"]["computers"], json!(["mac"]));
    assert!(first[0]["secret"].get("expires_ms").is_none());
    assert_eq!(
        first[0]["text"],
        "mac asks you to confirm what agents may do\nfixture args once confirmed: \"--one\"\n\
         It waits until you decide."
    );
    let pushes: Vec<crate::apns::Notice> = receiver.try_iter().collect();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].body, "mac asks you to confirm what agents may do");

    // Another worker waits for the very same: the card says so in place, its buttons anew.
    harness.lock().secret_requests = vec![raised(&["box"])];
    let cards = reread(&mut router);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["id"], first[0]["id"]);
    assert_eq!(
        cards[0]["secret"]["requester"]["computers"],
        json!(["mac", "box"])
    );
    let button = |card: &Value| card["secret"]["choices"][0]["data"].clone();
    let press = |card: &Value| {
        let data = button(card);
        let (id, data) = (card["id"].as_str().unwrap(), data.as_str().unwrap());
        hub.press(7, None, id, data, None, None).is_ok()
    };
    assert_ne!(button(&cards[0]), button(&first[0]));
    press(&first[0]);
    router.tick().unwrap();
    assert!(harness.lock().secret_decisions.is_empty());

    // One that came since the card was read is not decided by its press.
    harness.lock().secret_requests = vec![raised(&["box", "vm"])];
    assert!(press(&cards[0]));
    router.tick().unwrap();
    assert_eq!(
        harness.lock().secret_decisions,
        [json!({"request": "r-own", "allow": true, "scope": "once", "also": ["box-own"]})]
    );
    let settled = &secret_cards(&hub)[0];
    assert_eq!(settled["secret"]["decision"]["state"], "allowed");
}

/// A computer the card named and that is out of reach at the press is named in the answer.
#[test]
fn a_press_names_the_computers_of_the_card_it_did_not_reach() {
    const BOX: &str = "00112233aabbccdd";
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    let away = vendetta_protocol::worker_prompt(BOX, "r-own");
    harness.lock().secret_requests = vec![own_card(&[("box", &away)])];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let card = secret_cards(&hub).remove(0);
    let data = card["secret"]["choices"][0]["data"].as_str().unwrap();
    // It goes to sleep just before the press, which nothing told the card of.
    harness.lock().secret_requests = vec![own_card(&[])];
    harness.lock().secrets_unanswered = vec![BOX.into()];
    let id = card["id"].as_str().unwrap();
    hub.press(7, None, id, data, None, None).unwrap();
    router.tick().unwrap();
    assert_eq!(
        harness.lock().secret_decisions,
        [json!({"request": "r-own", "allow": true, "scope": "once"})]
    );
    let state = hub.lock();
    let toast = state.direct.last().unwrap();
    assert_eq!(toast.connection, 7);
    let text = toast.payload["text"].as_str().unwrap();
    assert!(
        text.contains("Not on box, which gets its own card"),
        "{text}"
    );
}

/// A card open as the app service restarts ends on every device, whether it still waits then,
/// and so comes as a new card, or was decided meanwhile.
#[test]
fn a_card_open_at_a_restart_leaves_no_dead_copy() {
    for still_waits in [true, false] {
        let (directory, harness, hub, mut router) = app_fixture("running");
        router.configure_secret_approvals(true);
        let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
        router.set_inbox(inbox.clone());
        router.tick().unwrap();
        harness.lock().secret_requests = vec![own_card(&[])];
        inbox.push(secrets_changed());
        router.tick().unwrap();
        let old = secret_cards(&hub).remove(0);
        let mut phone = vendetta_kit::chat::Chat::new();
        phone.apply(&hub.lock().snapshot_json());
        let waiting = |phone: &vendetta_kit::chat::Chat| -> Vec<String> {
            let root = phone.state.messages.get("").map_or(&[][..], Vec::as_slice);
            let cards = vendetta_kit::secret_card::waiting(root).into_iter();
            cards.map(|card| card.id.clone()).collect()
        };
        assert_eq!(waiting(&phone), [old["id"].as_str().unwrap()]);
        drop(router);

        let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let mut router = open_with(
            directory.path().join(super::ROUTER_STATE),
            harness.clone(),
            false,
            stop.clone(),
            Box::new(crate::app::App::with_hub(hub.clone(), stop)),
        );
        router.configure_secret_approvals(true);
        router.set_inbox(inbox.clone());
        if !still_waits {
            harness.lock().secret_requests.clear();
        }
        router.tick().unwrap();
        router.tick().unwrap();
        // A device connected by then hears it.
        let cleared = events_since(&hub, 0)
            .iter()
            .any(|event| event["type"] == "buttons_cleared" && event["id"] == old["id"]);
        assert!(cleared, "still waits: {still_waits}");
        // One that connects later has it from the snapshot.
        phone.apply(&hub.lock().snapshot_json());
        let now: Vec<String> = secret_cards(&hub)
            .iter()
            .map(|card| card["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(now.len(), usize::from(still_waits));
        assert_eq!(waiting(&phone), now);
    }
}

/// A snapshot reaches back to the root chat's oldest open card, with nothing left out between.
#[test]
fn a_new_devices_snapshot_holds_a_buried_open_card() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    harness.lock().secret_requests = vec![own_card(&[])];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let card = secret_cards(&hub).remove(0);
    let mut app = crate::app::App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    let root = app.root_chat().unwrap();
    for n in 0..30 {
        let note = vendetta_chat_router::Rendered {
            payload: json!({"text": format!("note {n}")}),
        };
        app.send_tracked(&root, &note).unwrap();
    }
    let carried = |hub: &crate::app::Hub| {
        let snapshot = hub.lock().snapshot_json();
        let messages = snapshot["messages"].as_array().unwrap().iter();
        let root = messages.filter(|message| message.get("topic").is_none());
        root.map(|message| message["id"].clone())
            .collect::<Vec<_>>()
    };
    let shown = carried(&hub);
    assert_eq!(shown.len(), 31);
    assert_eq!(shown[0], card["id"]);
    // Nor does the chat's limit take it.
    for n in 0..400 {
        let note = vendetta_chat_router::Rendered {
            payload: json!({"text": format!("later {n}")}),
        };
        app.send_tracked(&root, &note).unwrap();
    }
    let shown = carried(&hub);
    assert_eq!(shown.len(), 400);
    assert_eq!(shown[0], card["id"]);
    // Decided, it takes no more room there.
    harness.lock().secret_requests.clear();
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(carried(&hub).len(), 20);
}

/// A device that names the open card among what it holds keeps it open.
#[test]
fn a_device_that_holds_an_open_card_keeps_it_when_it_reconnects() {
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    harness.lock().secret_requests = vec![own_card(&[])];
    inbox.push(secrets_changed());
    router.tick().unwrap();
    let mut phone = vendetta_kit::chat::Chat::new();
    phone.apply(&hub.lock().snapshot_json());
    let mut reconnect = || {
        let keys = phone.known_keys(100);
        let held = keys.len();
        let known = crate::app::Known::new(keys, crate::app_devices::now_ms());
        let features = crate::app_wire::Features::default();
        let snapshot = hub.lock().snapshot("d", features, &known);
        phone.apply(&crate::app_wire::frame("snapshot", &snapshot));
        let root = phone.state.messages.get("").map_or(&[][..], Vec::as_slice);
        (held, vendetta_kit::secret_card::waiting(root).len())
    };
    for _ in 0..2 {
        let (held, open) = reconnect();
        assert!(held > 0);
        assert_eq!(open, 1);
    }
    // Decided while it was away, it ends there.
    harness.lock().secret_requests.clear();
    inbox.push(secrets_changed());
    router.tick().unwrap();
    assert_eq!(reconnect().1, 0);
}

/// The card `mac` raised itself, which stands for `others` too, each a name and its request.
fn own_card(others: &[(&str, &str)]) -> Value {
    let also: Vec<Value> = others
        .iter()
        .map(|(name, request)| json!({"request": request, "name": name}))
        .collect();
    json!({"id": "r-own", "access": "confirm", "at_ms": 0,
        "expires_ms": vendetta_protocol::secrets::UNTIL_DECIDED_MS, "scopes": ["once"],
        "requester": {"kind": "worker", "name": "mac", "also": also},
        "confirm": {"subject": "owner_agents", "title": "what agents may do", "hash": "h",
            "changes": [{"title": "fixture args once confirmed", "detail": "\"--one\""}]}})
}

/// The events the devices were told after `cursor`.
fn events_since(hub: &crate::app::Hub, cursor: u64) -> Vec<Value> {
    let state = hub.lock();
    let events = state.events_after(&state.epoch, cursor).unwrap();
    events
        .iter()
        .map(|event| serde_json::from_str(event).unwrap())
        .collect()
}

#[test]
fn an_app_secret_card_of_a_worker_out_of_reach_stays_until_it_answers() {
    const WORKER: &str = "00112233aabbccdd";
    let (_directory, harness, hub, mut router) = app_fixture("running");
    router.configure_secret_approvals(true);
    let inbox = Arc::new(vendetta_chat_router::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let id = vendetta_protocol::worker_prompt(WORKER, "r8");
    let mut request = secret_request(&id, false);
    request["requester"]["worker"] = json!("studio");
    let reread = |router: &mut Router| {
        inbox.push(secrets_changed());
        router.tick().unwrap();
        secret_cards(&hub)
    };
    harness.lock().secret_requests = vec![request.clone(), secret_request("r9", false)];
    let cards = reread(&mut router);
    assert_eq!(cards.len(), 2);
    let text = cards[0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Agent “Release” (omp, project, on studio) asks for a secret"),
        "{text}"
    );
    assert_eq!(cards[0]["secret"]["requester"]["worker"], "studio");

    // Its worker does not answer: its card waits, and this worker's own, gone, is settled.
    harness.lock().secret_requests.clear();
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    let cards = reread(&mut router);
    assert!(cards[0].get("buttons").is_some(), "{}", cards[0]);
    assert_eq!(cards[1]["secret"]["decision"], json!({"state": "closed"}));
    // A press decides nothing, and leaves the card as it is. It asks for that one
    // request, so a card of this worker's own waits for no other's.
    harness.lock().secret_reads.clear();
    assert!(app_press(&hub, &topic, "Once"));
    let cards = reread(&mut router);
    assert!(
        harness
            .lock()
            .secret_reads
            .contains(&json!({"request": id}))
    );
    assert!(harness.lock().secret_decisions.is_empty());
    assert!(cards[0].get("buttons").is_some(), "{}", cards[0]);

    // It answers, and goes before the decision leaves.
    harness.lock().secret_requests = vec![request];
    harness.lock().secrets_unanswered.clear();
    harness.lock().refuse_secret_decide =
        Some("worker_unreachable: studio is not linked to the coordinator now".into());
    assert!(app_press(&hub, &topic, "Once"));
    let cards = reread(&mut router);
    assert!(cards[0].get("buttons").is_some(), "{}", cards[0]);

    // The link ends with the decision on its way: whether it was made is unknown.
    // Open there still, the request gets a new card, and a late tap on the first
    // one decides nothing.
    harness.lock().refuse_secret_decide =
        Some("worker_uncertain: worker_unreachable: the link ended; it may have run".into());
    let first = reread(&mut router).remove(0);
    assert!(app_press(&hub, &topic, "Once"));
    router.tick().unwrap();
    router.tick().unwrap();
    let cards = secret_cards(&hub);
    assert_eq!(cards[0]["secret"]["decision"], json!({"state": "closed"}));
    assert_eq!(cards.len(), 3);
    harness.lock().refuse_secret_decide = None;
    let once = first["buttons"][0]
        .as_array()
        .unwrap()
        .iter()
        .find(|button| button["text"] == "Once")
        .unwrap();
    let (message, data) = (
        first["id"].as_str().unwrap(),
        once["data"].as_str().unwrap(),
    );
    let late = hub.press(7, Some(topic.clone()), message, data, None, None);
    assert!(late.is_err());
    reread(&mut router);
    assert!(harness.lock().secret_decisions.is_empty());

    // Decided once, however often it is tapped.
    assert!(app_press(&hub, &topic, "Once"));
    assert!(app_press(&hub, &topic, "Once"));
    let cards = reread(&mut router);
    assert_eq!(
        harness.lock().secret_decisions,
        [json!({"request": id, "allow": true, "scope": "once"})]
    );
    assert_eq!(
        cards[2]["secret"]["decision"],
        json!({"state": "allowed", "scope": "once"})
    );
    assert_eq!(cards.len(), 3);
}

#[test]
fn a_shared_chat_shows_the_other_persons_prompt_even_in_the_same_words() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    // Ana (this person) says hi from her app; Georgi, who shares the chat, says hi too.
    app_text(&hub, &topic, "hi");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        // Each prompt with the sharer's worker's line naming who sent it.
        h.transcript_history = vec![
            json!({"owner":true,"text":"Vendetta: from \"Ana\".\nhi","ts_ms":now_ms(),"key":7}),
            json!({"owner":false,"text":"Hello Ana","ts_ms":now_ms() + 500,"key":8}),
            json!({"owner":true,"text":"Vendetta: from \"Georgi\".\nhi","ts_ms":now_ms() + 1_000,"key":9}),
        ];
        // The worker lists hers as she reached it, another person: her line
        // says it is hers here.
        let hash = vendetta_protocol::reference::prompt_hash;
        h.prompts = vec![
            json!({"prompt":"p2","conversation_key":"conversation-a","changed_ms":2,
                "origin":{"kind":"person","name":"Georgi"},
                "text_hash":hash("Vendetta: from \"Georgi\".\nhi")}),
            json!({"prompt":"p1","conversation_key":"conversation-a","changed_ms":1,
                "origin":{"kind":"person","name":"Ana"},
                "text_hash":hash("Vendetta: from \"Ana\".\nhi")}),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Hello Georgi")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let owner: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .collect();
    // Hers shows once, as she sent it; his as his, with his name.
    assert_eq!(owner.len(), 2, "{owner:?}");
    let (theirs, hers): (Vec<&Value>, Vec<&Value>) = owner
        .iter()
        .partition(|message| message.get("origin").is_some());
    assert!(
        hers[0]["text"] == "hi" && hers[0]["history"] != true,
        "{owner:?}"
    );
    assert_eq!(theirs[0]["text"], "hi");
    assert_eq!(
        theirs[0]["origin"],
        json!({"kind":"person","name":"Georgi"})
    );
}

#[test]
fn this_persons_message_in_a_chat_shared_with_them_shows_once() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let asked = "Vendetta: make the header smaller";
    app_text(&hub, &topic, asked);
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        // As the sharer's worker writes a person's prompt.
        h.transcript_history = vec![
            json!({"owner":true,"text":format!("Vendetta: from \"Ana\".\n> {asked}"),
                "ts_ms":now_ms(),"key":7}),
            json!({"owner":false,"text":"Done","ts_ms":now_ms() + 500,"key":8}),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Smaller")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let owner: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .collect();
    assert_eq!(owner.len(), 1, "{owner:?}");
    assert_eq!(owner[0]["text"], asked);
}

#[test]
fn a_mention_in_a_shared_chat_shows_to_both_without_its_references() {
    use vendetta_protocol::{prompt_lines::written, rpc::conversation as rpc};
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let block = format!(
        "{}\n- @Photo 1: the photo attached to this message",
        crate::app_wire::REFERENCES_START
    );
    let (hers, his) = ("Circle @Photo 1", "Crop @Photo 1");
    let message = |words: &str| format!("{words}\n\n{block}");
    app_text(&hub, &topic, &message(hers));
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        // Each as the sharer's worker writes a person's from their app.
        let entry = |name: &str, words: &str, ts: i64, key: u64| {
            let origin = rpc::Origin {
                via: Some(rpc::Via {
                    kind: rpc::ViaKind::App,
                    name: None,
                }),
                ..rpc::Origin::of(rpc::OriginKind::Person, Some(name.into()))
            };
            json!({"owner":true,"ts_ms":ts,"key":key,
                "text":format!("Vendetta: from \"{name}\".\n{}", written(&origin, &message(words)))})
        };
        h.transcript_history = vec![
            entry("Ana", hers, now_ms(), 7),
            json!({"owner":false,"text":"Done","ts_ms":now_ms() + 500,"key":8}),
            entry("Georgi", his, now_ms() + 1_000, 9),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Cropped")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let mut shown: Vec<String> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .map(|message| {
            let text = message["text"].as_str().unwrap();
            let (words, links) = vendetta_kit::mentions::shown(text)
                .unwrap_or_else(|| panic!("its references read back: {text}"));
            assert_eq!(links.len(), 1, "{links:?}");
            words
        })
        .collect();
    shown.sort();
    assert_eq!(shown, [hers, his]);
}

#[test]
fn a_prompt_with_a_sender_line_takes_the_rest_of_its_sender_from_the_worker() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let hash = vendetta_protocol::reference::prompt_hash;
    let daily = "Vendetta: from \"Ana\".\nWhat is new today?";
    {
        let mut h = harness.lock();
        h.transcript_history =
            vec![json!({"owner":true,"text":daily,"ts_ms":1_700_000_001_000_i64,"key":8})];
        // The schedule, which its line does not name.
        h.prompts = vec![
            json!({"prompt":"p2","conversation_key":"conversation-a","changed_ms":2,
                "origin":{"kind":"schedule","name":"daily"},"text_hash":hash(daily)}),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Done")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let origin = |text: &str| {
        app_messages(&hub)
            .into_iter()
            .find(|message| message["from"] == "owner" && message["text"] == text)
            .unwrap_or_else(|| panic!("{text}"))["origin"]
            .clone()
    };
    assert_eq!(
        origin("What is new today?"),
        json!({"kind":"schedule","name":"daily"})
    );
}

#[test]
fn a_shared_chats_team_update_is_vendettas_and_the_owners_quoted_line_shows_once() {
    use vendetta_protocol::prompt_lines::TEAM_UPDATE;
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let asked = TEAM_UPDATE;
    app_text(&hub, &topic, asked);
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.transcript_history = vec![
            json!({"owner":true,"text":format!("> {asked}"),"ts_ms":now_ms(),"key":7}),
            json!({"owner":false,"text":"News of your team","ts_ms":now_ms() + 500,"key":8}),
            json!({"owner":true,"text":format!("Vendetta: from \"Ana\".\n{TEAM_UPDATE}\n\n- x"),
                "ts_ms":now_ms() + 1_000,"key":9,
                "origin":{"kind":"worker","name":"Team update"}}),
        ];
        h.batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "Noted")], false),
        );
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let owner: Vec<Value> = app_messages(&hub)
        .into_iter()
        .filter(|message| message["from"] == "owner")
        .collect();
    assert_eq!(owner.len(), 2, "{owner:?}");
    let (update, own): (Vec<&Value>, Vec<&Value>) = owner
        .iter()
        .partition(|message| message.get("origin").is_some());
    assert_eq!(own[0]["text"], asked);
    assert_eq!(
        update[0]["origin"],
        json!({"kind":"worker","name":"Team update"})
    );
    assert!(
        update[0]["text"].as_str().unwrap().starts_with(TEAM_UPDATE),
        "{owner:?}"
    );
}
