//! Questions and approvals: buttons, custom replies, menu receipts, and image replies.

use super::*;

pub(super) fn approval_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "answer_agent_approval")
        .map(|(_, args)| args.clone())
        .collect()
}

pub(super) fn open_approval(harness: &Arc<Mutex<Harness>>, id: &str) {
    let mut harness = harness.lock();
    harness.agents[0]["state"] = json!("approval");
    harness.approvals = vec![json!({"id": id, "tool": "Bash",
            "input": {"command": "rm -f /tmp/scratch/archive.zip", "description": "Remove the archive"},
            "full": {"command": "rm -f /tmp/scratch/archive.zip\nls /tmp/scratch",
                "description": "Remove the archive"},
            "whole": true, "reason": "rm can delete files"})];
}

/// The approval is listed while the chat reads what its agent did as it still ran: that
/// read knows of no approval, and the next one asks for it.
#[test]
fn an_approval_listed_during_a_read_gets_its_card() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().approval_buttons = true;
    harness.lock().todos = Some(json!({"phases": []}));
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let running = harness.lock().agents.clone();
    open_approval(&harness, &"a".repeat(32));
    {
        let mut harness = harness.lock();
        harness.after_todos = Some(std::mem::replace(&mut harness.agents, running));
        harness.hears_todos = Some(inbox.clone());
    }
    inbox.push(vendetta_protocol::Event::Transcript {
        process_key: "process-a".into(),
    });
    // Nothing more is told: the listing stays as it is.
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(harness.lock().after_todos.is_none(), "nothing was read");
    assert_eq!(router.state.topics[0].approvals.len(), 1);
}

#[test]
fn the_app_answers_a_permission_dialog_once_with_buttons_bound_to_it() {
    for allow in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        router.tick().unwrap();
        let menu = harness.lock().sent.last().unwrap().clone();
        let text = menu["text"].as_str().unwrap_or_default().to_owned();
        assert!(
            text.contains("Approval needed")
                && text.contains("Bash: rm -f /tmp/scratch/archive.zip")
                && text.contains("Remove the archive")
                && text.contains("rm can delete files"),
            "{menu}"
        );
        // The card carries the call whole, beside its text.
        assert_eq!(
            menu["approval"],
            json!({"tool": "Bash", "title": "Remove the archive",
                   "code": "rm -f /tmp/scratch/archive.zip\nls /tmp/scratch",
                   "reason": "rm can delete files", "answerable": {"by": "now"}})
        );
        // The buttons replace the notice that sent the owner to the terminal.
        assert!(!harness.lock().sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.contains("approve only in its provider terminal"))
        }));
        // Each look at the same dialog shows it once.
        router.tick().unwrap();
        assert_eq!(harness.lock().tracked.len(), 1);
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = button(&harness, if allow { "Allow once" } else { "Deny" });
        click(&harness, 1, destination.clone(), &data);
        router.tick().unwrap();
        let calls = approval_calls(&harness);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["approval_id"], "a".repeat(32));
        assert!(harness.lock().refusals.is_empty());
        assert_eq!(calls[0]["allow"], allow);
        assert!(router.state.topics[0].approvals.is_empty());
        let menus = harness.lock().tracked.clone();
        assert_eq!(harness.lock().cleared_keyboards, menus);
        // The card says how it ended; no notice repeats it.
        let decision = if allow {
            crate::app_wire::ApprovalDecision::Allowed
        } else {
            crate::app_wire::ApprovalDecision::Denied
        };
        assert_eq!(harness.lock().settled, vec![(menus[0].1.clone(), decision)]);
        assert!(!harness.lock().sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("You "))
        }));
        // The same press again sends nothing.
        click(&harness, 2, destination, &data);
        router.tick().unwrap();
        assert_eq!(approval_calls(&harness).len(), 1);
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn each_open_approval_a_subagents_too_has_a_card_answered_on_its_own() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    // The main loop's, and two subagents'.
    open_approval(&harness, &"a".repeat(32));
    for (id, task) in [("b", "Clean up"), ("c", "Review")] {
        let mut harness = harness.lock();
        let mut open = harness.approvals[0].clone();
        open["id"] = json!(id.repeat(32));
        open["agent"] = json!(task);
        harness.approvals.push(open);
    }
    router.tick().unwrap();
    let cards: Vec<Value> = harness
        .lock()
        .sent
        .iter()
        .filter(|sent| sent["approval"].is_object())
        .cloned()
        .collect();
    let agents: Vec<Value> = cards
        .iter()
        .map(|card| card["approval"]["agent"].clone())
        .collect();
    assert_eq!(agents, [Value::Null, json!("Clean up"), json!("Review")]);
    let messages: Vec<String> = harness
        .lock()
        .tracked
        .iter()
        .map(|(_, id)| id.clone())
        .collect();
    assert_eq!(messages.len(), 3);
    // The second's Allow answers the second alone; the others keep theirs.
    let press = |card: &Value, button: usize| {
        let data = &card["reply_markup"]["inline_keyboard"][0][button]["callback_data"];
        data.as_str().unwrap().to_owned()
    };
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination.clone(), &press(&cards[1], 0));
    router.tick().unwrap();
    let calls = approval_calls(&harness);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["approval_id"], "b".repeat(32));
    use crate::app_wire::ApprovalDecision;
    assert_eq!(
        harness.lock().settled,
        [(messages[1].clone(), ApprovalDecision::Allowed)]
    );
    assert_eq!(router.state.topics[0].approvals.len(), 2);
    // The first closes in the terminal; the third is still answered.
    harness.lock().approvals.remove(0);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().settled[1],
        (messages[0].clone(), ApprovalDecision::Closed)
    );
    click(&harness, 2, destination, &press(&cards[2], 1));
    router.tick().unwrap();
    let calls = approval_calls(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["approval_id"], "c".repeat(32));
    assert_eq!(calls[1]["allow"], false);
    assert!(router.state.topics[0].approvals.is_empty());
    assert_eq!(harness.lock().tracked.len(), 3, "each shown once");
}

#[test]
fn a_card_shows_every_argument_and_says_when_its_harness_left_some_out() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    harness.lock().approvals = vec![json!({"id": "a".repeat(32), "tool": "mail_send",
            "input": {"description": "Send the summary", "to": "ana@example.com"},
            "reason": null})];
    router.tick().unwrap();
    let menu = harness.lock().sent.last().unwrap().clone();
    let text = menu["text"].as_str().unwrap_or_default();
    assert!(
        text.contains("mail_send: ana@example.com\nSend the summary"),
        "{menu}"
    );
    assert_eq!(
        menu["approval"],
        json!({"tool": "mail_send", "partial": true, "answerable": {"by": "now"},
               "args": "description: Send the summary\nto: ana@example.com"})
    );
}

#[test]
fn approval_buttons_go_when_the_dialog_closes_or_changes_and_a_refused_answer_says_so() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    let first = harness.lock().tracked.clone();
    // Another dialog replaces the first's buttons.
    open_approval(&harness, &"b".repeat(32));
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards, first);
    assert_eq!(harness.lock().tracked.len(), 2);
    // Answered in the terminal: the buttons go, and nothing is sent.
    harness.lock().approvals.clear();
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards.len(), 2);
    assert!(
        harness
            .lock()
            .settled
            .iter()
            .all(|(_, decision)| *decision == crate::app_wire::ApprovalDecision::Closed)
    );
    assert!(router.state.topics[0].approvals.is_empty());
    assert!(approval_calls(&harness).is_empty());
    // A press the agent refuses sends nothing else and says so.
    open_approval(&harness, &"c".repeat(32));
    router.tick().unwrap();
    harness.lock().approval_receipt =
        Some(json!({"id": "live-a", "answered": false, "rejected": true}));
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination, &button(&harness, "Allow once"));
    router.tick().unwrap();
    assert_eq!(approval_calls(&harness).len(), 1);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("Nothing was sent"))
    );
    assert!(!harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("You allowed it"))
    }));
}

/// The open approval is a plan.
fn open_plan(harness: &Arc<Mutex<Harness>>, id: &str, plan: &str) {
    open_approval(harness, id);
    harness.lock().approvals = vec![json!({"id": id, "tool": "ExitPlanMode", "input": {},
            "plan": plan, "reason": null})];
}

#[test]
fn a_plan_is_approved_or_rejected_with_words_where_it_is_shown_whole() {
    for (press, words, asked) in [
        ("Approve", None, json!({"allow": true})),
        ("Reject", None, json!({"allow": false})),
        (
            "Reject",
            Some("Smaller steps"),
            json!({"allow": false, "words": "Smaller steps"}),
        ),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_plan(&harness, &"a".repeat(32), "# Move the shop");
        router.tick().unwrap();
        let card = harness.lock().sent.last().unwrap().clone();
        assert_eq!(
            card["approval"],
            json!({"tool": "ExitPlanMode", "title": "Plan", "code": "# Move the shop",
                   "plan": true, "answerable": {"by": "now"}})
        );
        // Its words are its card's alone: a push or a preview says that it waits.
        let text = card["text"].as_str().unwrap();
        assert!(!text.contains("Move the shop"), "{text}");
        let destination = router.state.topics[0].destination.clone().unwrap();
        click(&harness, 1, destination, &button(&harness, press));
        if let Some(update) = harness.lock().rich_updates.last_mut() {
            update.secret_value =
                words.map(|words| vendetta_protocol::secrets::SecretValue::new(words.into()));
        }
        router.tick().unwrap();
        let calls = approval_calls(&harness);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["approval_id"], "a".repeat(32));
        assert_eq!(calls[0]["allow"], asked["allow"]);
        assert_eq!(calls[0]["words"], asked["words"]);
    }
}

#[test]
fn an_approval_that_offers_a_rule_is_allowed_for_good_and_refused_with_words() {
    for (press, words, asked) in [
        ("always", None, json!([true, true, null])),
        ("allow", None, json!([true, null, null])),
        ("deny", Some("Use y"), json!([false, null, "Use y"])),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        let rule = "Bash(make *) until this agent ends";
        for open in &mut harness.lock().approvals {
            open["always"] = json!(rule);
            open["words"] = json!(true);
        }
        router.tick().unwrap();
        let card = harness.lock().sent.last().unwrap().clone();
        assert_eq!(card["always"]["says"], rule);
        assert_eq!(card["deny_words"], true);
        // Beside the card, as an app that doesn't know them shows it as ever.
        assert!(card["approval"].get("always").is_none());
        let shown = card["reply_markup"]["inline_keyboard"][0].as_array();
        assert_eq!(shown.unwrap().len(), 2);
        let data = card["always"]["data"].as_str().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        click(&harness, 1, destination, &data.replace("always", press));
        if let Some(update) = harness.lock().rich_updates.last_mut() {
            update.secret_value =
                words.map(|words| vendetta_protocol::secrets::SecretValue::new(words.into()));
        }
        router.tick().unwrap();
        let calls = approval_calls(&harness);
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(json!([call["allow"], call["always"], call["words"]]), asked);
    }
}

#[test]
fn always_allow_is_refused_when_the_dialog_did_not_offer_one() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    let allow = button(&harness, "Allow once");
    let always = allow.replace(":allow", ":always");
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination.clone(), &always);
    router.tick().unwrap();
    assert!(approval_calls(&harness).is_empty());
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("not offered")),
        "{:?}",
        harness.lock().callbacks
    );
    // The dialog stayed open and can still be answered normally.
    click(&harness, 2, destination, &allow);
    router.tick().unwrap();
    let calls = approval_calls(&harness);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["allow"], true);
    assert!(calls[0].get("always").is_none());
}

#[test]
fn a_plan_that_changed_has_a_card_of_its_own_and_the_old_ones_answer_does_nothing() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_plan(&harness, &"a".repeat(32), "# One");
    router.tick().unwrap();
    let old = button(&harness, "Approve");
    // It changes as the owner presses: the agent has another.
    open_plan(&harness, &"b".repeat(32), "# Two");
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination, &old);
    router.tick().unwrap();
    router.tick().unwrap();
    let answered = approval_calls(&harness);
    assert!(
        answered
            .iter()
            .all(|call| call["approval_id"] == "a".repeat(32)),
        "{answered:?}"
    );
    let harness = harness.lock();
    assert!(
        harness
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("Nothing was sent")),
        "{:?}",
        harness.callbacks
    );
    assert_eq!(harness.approvals.len(), 1, "the new one waits");
    let shown = harness.sent.last().unwrap();
    assert_eq!(shown["approval"]["code"], "# Two");
}

/// Telegram and Discord, whose transports have no approval buttons.
#[test]
fn a_chat_service_neither_shows_a_plan_nor_answers_one() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    open_plan(&harness, &"a".repeat(32), "# Move the shop");
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    let sent = format!("{:?}", harness.lock().sent);
    assert!(!sent.contains("Move the shop") && !sent.contains("Approve"));
    // A press made up for it reaches no agent.
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness
        .lock()
        .tracked
        .push((destination.clone(), "1".into()));
    for (sequence, data) in ["a:t:approve", "a:t:reject"].into_iter().enumerate() {
        click(&harness, sequence as i64 + 1, destination.clone(), data);
        router.tick().unwrap();
    }
    assert!(approval_calls(&harness).is_empty());
}

#[test]
fn a_chat_service_never_offers_approval_buttons() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name.contains("approval"))
    );
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("approve only in its provider terminal"))
    }));
}

#[test]
fn question_buttons_bind_to_topic_and_never_become_terminal_input() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let menu_id = harness.lock().send_attempts.to_string();
    // An already-visible menu can lack a saved receipt at worker startup.
    router.state.topics[0].question_menus.clear();
    router.persist().unwrap();
    let data = button(&harness, "2");
    click(
        &harness,
        1,
        super::super::tests::destination(Some("999")),
        &data,
    );
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    click(&harness, 2, destination.clone(), &data);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().cleared_keyboards,
        [(destination.clone(), menu_id)]
    );
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["selected_options"],
        json!(["Choice B sentinel"])
    );
    let receipts: Vec<_> = harness
        .lock()
        .sent
        .iter()
        .filter(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains("Choice: Choice B sentinel"))
        })
        .cloned()
        .collect();
    assert_eq!(receipts.len(), 1);
    assert!(
        !receipts[0]["text"]
            .as_str()
            .unwrap()
            .contains("Choice A sentinel")
    );
    assert_eq!(receipts[0]["markdown"], false);
    assert!(mutations(&harness).is_empty());
    click(&harness, 3, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel"));
    assert!(router.state.topics[0].pending.is_none());
}

/// Its keeper asks and takes the answer, though its harness has no native questions in a terminal.
#[test]
fn an_agent_without_a_terminal_asks_and_is_answered_through_its_keeper() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().agents[0]["provider"] = json!("agy");
    harness.lock().agents[0]["headless"] = json!(true);
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, destination, &data);
    router.tick().unwrap();
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["selected_options"],
        json!(["Choice B sentinel"])
    );
}

#[test]
fn custom_question_replies_require_exact_prompt_and_never_fall_through() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Other / custom"),
    );
    router.tick().unwrap();
    let reply_id = harness.lock().send_attempts.to_string();
    let mut reply = rich_update(2, destination.clone());
    reply.text = Some("private custom sentinel".into());
    reply.reply_to = Some("wrong-prompt".into());
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    let menus = harness.lock().tracked.clone();
    reply.sequence = 3;
    reply.reply_to = Some(reply_id);
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["custom_input"],
        "private custom sentinel"
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    reply.sequence = 4;
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("sentinel")
    );
}

#[test]
fn desktop_custom_reply_accepts_selected_question_menu_once() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let menu = harness.lock().tracked.last().unwrap().1.clone();
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Other / custom"),
    );
    router.tick().unwrap();
    let mut reply = rich_update(2, destination);
    reply.reply_to = Some(menu);
    reply.text = Some("desktop custom sentinel".into());
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    let answers = native_answers(&harness);
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0]["answers"][0]["custom_input"],
        "desktop custom sentinel"
    );
    reply.sequence = 3;
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn question_menu_receipts_survive_restart_and_clear_on_cancel_or_local_answer() {
    for cancel in [false, true] {
        let (directory, harness, mut router) = fixture("input");
        pending_question(&harness);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = button(&harness, "Cancel");
        let menus = harness.lock().tracked.clone();
        drop(router);
        let mut router = reopen(&directory, &harness);
        if cancel {
            click(&harness, 1, destination, &data);
        } else {
            harness.lock().questions.clear();
            harness.lock().agents[0]["question_pending"] = json!(false);
        }
        router.tick().unwrap();
        assert_eq!(harness.lock().cleared_keyboards, menus);
        assert_eq!(native_answers(&harness).len(), usize::from(cancel));
    }
}

#[test]
fn an_open_question_whose_card_a_restart_lost_is_shown_again_once() {
    // A chat service still shows its card and cannot say; the app's chats
    // after a restart hold none, and one that still holds it shows it.
    for (shown, again) in [(None, false), (Some(false), true), (Some(true), false)] {
        let (directory, harness, mut router) = fixture("input");
        pending_question(&harness);
        router.tick().unwrap();
        let menus = harness.lock().tracked.clone();
        assert_eq!(menus.len(), 1);
        drop(router);
        harness.lock().shown = shown.map(|kept| {
            menus
                .iter()
                .filter(|_| kept)
                .map(|(_, id)| id.clone())
                .collect()
        });
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        router.tick().unwrap();
        let tracked = harness.lock().tracked.len();
        assert_eq!(tracked, if again { 2 } else { 1 }, "{shown:?}");
        assert!(native_answers(&harness).is_empty());
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn uncertain_keyboard_cleanup_never_replays_accepted_answer_or_edit() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    let menus = harness.lock().tracked.clone();
    harness.lock().fail_edit = true;
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().cleared_keyboards, menus);
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().fail_edit = false;
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn uncertain_answer_receipt_never_resubmits_or_persists_choices() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    let next_send = harness.lock().send_attempts + 1;
    harness.lock().fail_send_at = Some(next_send);
    click(&harness, 1, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(router.state.topics[0].pending.is_none());
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel"));
    let attempts = harness.lock().send_attempts;
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[test]
fn unconfirmed_question_answer_is_never_replayed_and_never_blocks_the_chat() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    harness.lock().fail_input = true;
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("Choice: Choice A sentinel"))
    }));
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
}

#[test]
fn definite_native_rejection_allows_a_new_explicit_answer_attempt() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    harness.lock().reject_answer = true;
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("Choice: Choice A sentinel"))
    }));
    assert!(router.state.topics[0].pending.is_none());
    harness.lock().reject_answer = false;
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 2);
    assert!(!router.state.topics[0].question_pending);
}

#[test]
fn photo_captions_preserve_text_and_file_delivery_is_private() {
    let (directory, harness, mut router) = fixture("running");
    let mut other = agent("running");
    other["id"] = json!("live-b");
    other["provider"] = json!("claude");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    {
        let mut harness = harness.lock();
        harness.agents.push(other);
        harness.native_images.insert("live-a".into());
        harness.photos.insert("image".into(), image_bytes());
    }
    router.tick().unwrap();
    for (sequence, topic) in router.state.topics.iter().enumerate() {
        let mut update = rich_update(sequence as i64, topic.destination.clone().unwrap());
        update.text = Some(
            if topic.provider == "omp" {
                "Explain this photo."
            } else {
                "private photo sentinel"
            }
            .into(),
        );
        update.photo = Some(vendetta_media::RemotePhoto {
            id: "image".into(),
            unique_id: "unique".into(),
            size: Some(image_bytes().len() as u64),
        });
        harness.lock().rich_updates.push(update);
    }
    router.tick().unwrap();
    let harness = harness.lock();
    assert!(
        !harness
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent")
    );
    let native = &harness
        .calls
        .iter()
        .find(|(name, _)| name == "send_image")
        .unwrap()
        .1;
    assert_eq!(native["id"], "live-a");
    assert_eq!(native["text"], "Explain this photo.");
    assert_eq!(
        STANDARD
            .decode(native["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        image_bytes()
    );
    let prompt = &harness
        .calls
        .iter()
        .find(|(name, args)| name == "send_message" && args["id"] == "live-b")
        .unwrap()
        .1["text"];
    let cached = fs::read_dir(directory.path().join("state.media"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(&cached).unwrap(), image_bytes());
    assert_eq!(fs::metadata(&cached).unwrap().mode() & 0o777, 0o600);
    assert!(
        prompt
            .as_str()
            .unwrap()
            .contains(&serde_json::to_string(&cached).unwrap())
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel") && !checkpoint.contains(cached.to_str().unwrap()));
}

#[test]
fn image_reply_keeps_both_images_and_caption_in_one_submission() {
    for provider in ["omp", "claude"] {
        let (directory, harness, mut router) = fixture("running");
        let current = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC").unwrap();
        {
            let mut state = harness.lock();
            state.agents[0]["provider"] = json!(provider);
            state.native_images.insert("live-a".into());
            state.photos.insert("referenced".into(), image_bytes());
            state.photos.insert("current".into(), current.clone());
        }
        router.tick().unwrap();
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.text = Some("Compare these images.".into());
        incoming.reply_photo = Some(super::super::super::ReplyPhoto {
            photo: vendetta_media::RemotePhoto {
                id: "referenced".into(),
                unique_id: "original-id".into(),
                size: None,
            },
            caption: Some("private original caption".into()),
        });
        incoming.photo = Some(vendetta_media::RemotePhoto {
            id: "current".into(),
            unique_id: "current-id".into(),
            size: None,
        });
        harness.lock().rich_updates.push(incoming.clone());
        router.tick().unwrap();
        router.tick().unwrap();
        let calls = harness.lock().calls.clone();
        let submissions: Vec<_> = calls
            .iter()
            .filter(|(name, _)| {
                matches!(
                    name.as_str(),
                    "send_image" | "send_message" | "interrupt_agent"
                )
            })
            .collect();
        assert_eq!(submissions.len(), 1);
        let (name, payload) = submissions[0];
        let prompt = payload["text"].as_str().unwrap();
        assert!(
            prompt.contains("private original caption") && prompt.contains("Compare these images.")
        );
        if provider == "omp" {
            assert_eq!(name, "send_image");
            let received: Vec<_> = payload["images"]
                .as_array()
                .unwrap()
                .iter()
                .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
                .collect();
            assert_eq!(received, vec![image_bytes(), current]);
        } else {
            assert_eq!(name, "send_message");
            let files: Vec<_> = fs::read_dir(directory.path().join("state.media"))
                .unwrap()
                .map(|file| file.unwrap().path())
                .collect();
            assert_eq!(files.len(), 2);
            for path in files {
                assert!(prompt.contains(&serde_json::to_string(&path).unwrap()));
                assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
            }
        }
        let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!checkpoint.contains("private original caption"));
        assert!(!checkpoint.contains("original-id"));
        incoming.sequence = 2;
        harness.lock().photos.remove("referenced");
        harness.lock().rich_updates.push(incoming);
        let _ = router.tick();
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| matches!(
                    name.as_str(),
                    "send_image" | "send_message" | "interrupt_agent"
                ))
                .count(),
            1,
            "Missing reply image must not submit the new image alone"
        );
    }
}

#[test]
fn image_reply_with_voice_uses_the_transcribed_reply_as_native_caption() {
    let (_directory, harness, mut router) =
        voice_fixture("running", "Describe the highlighted area");
    queue_voice(&router, &harness, 1);
    {
        let mut state = harness.lock();
        state.native_images.insert("live-a".into());
        state.photos.insert("referenced".into(), image_bytes());
        state.rich_updates[0].reply_photo = Some(super::super::super::ReplyPhoto {
            photo: vendetta_media::RemotePhoto {
                id: "referenced".into(),
                unique_id: "original-id".into(),
                size: None,
            },
            caption: Some("Original diagram".into()),
        });
    }
    tick_voice(&mut router).unwrap();
    let state = harness.lock();
    let submissions: Vec<_> = state
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image")
        .collect();
    assert_eq!(submissions.len(), 1);
    let prompt = submissions[0].1["text"].as_str().unwrap();
    assert!(prompt.contains("Original diagram"));
    assert!(prompt.ends_with("Describe the highlighted area"));
    assert_eq!(submissions[0].1["images"].as_array().unwrap().len(), 1);
    assert!(state.sent.iter().any(|message| {
        message["text"].as_str().is_some_and(|text| {
            text.ends_with("\n\nDescribe the highlighted area")
                && !text.contains("Original diagram")
        })
    }));
}

#[test]
fn an_answered_question_whose_status_lags_is_not_announced_unreachable() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination, &button(&harness, "2"));
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    // The bridge has no question; the provider's status record still says one is open.
    harness.lock().agents[0]["question_pending"] = json!(true);
    harness.lock().agents[0]["state"] = json!("input");
    router.tick().unwrap();
    harness.lock().agents[0]["question_pending"] = json!(false);
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("no active native question bridge"))
    }));
}

#[test]
fn unsupported_questions_block_text_and_photos_but_not_normal_input() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().agents[0]["provider"] = json!("claude");
    harness.lock().agents[0]["question_pending"] = json!(true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "not a menu key", false);
    let mut photo = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    photo.photo = Some(vendetta_media::RemotePhoto {
        id: "not-downloaded".into(),
        unique_id: "unique".into(),
        size: None,
    });
    harness.lock().rich_updates.push(photo);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents[0]["question_pending"] = json!(false);
    update(&mut router, &harness, 3, "ordinary new prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn final_image_delivery_checkpoints_and_never_replays_uncertain_uploads() {
    for fail in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let mut value = batch("image-done", &[("image-message", "one|two")], false);
        value["messages"][0]["images"] =
            json!([{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}]);
        {
            let mut harness = harness.lock();
            harness.batches.insert(Some("baseline".into()), value);
            if fail {
                harness.fail_send_at = Some(harness.send_attempts + 3);
            }
        }
        router.tick().unwrap();
        assert_eq!(replies(&harness), ["one", "two"]);
        let attempts = harness.lock().send_attempts;
        if !fail {
            assert_eq!(harness.lock().sent_images[0].1, image_bytes());
        }
        drop(router);
        harness.lock().fail_send_at = None;
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        assert_eq!(harness.lock().send_attempts, attempts);
        assert_eq!(harness.lock().sent_images.len(), usize::from(!fail));
    }
}

#[test]
fn explicit_photo_export_is_read_only_even_during_provider_approval() {
    let (directory, harness, mut router) = fixture("approval");
    let path = directory.path().join("returned image.png");
    fs::write(&path, image_bytes()).unwrap();
    harness.lock().agents[0]["cwd"] = json!(directory.path());
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/photo returned image.png", false);
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    assert!(mutations(&harness).is_empty());
}

#[test]
fn a_dialog_only_the_terminal_answers_is_told_once_with_its_choices_and_again_once_reopened() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let dialog = |id: &str| {
        json!({"id": id, "header": "Model switch",
               "question": "Fable 5.2's safeguards flagged this message. Switch to Opus 5.5 and keep going whenever this happens?",
               "options": [{"label": "Switch automatically", "description": "Continue on Opus 5.5 now, and switch without asking from now on"},
                           {"label": "Stay on Fable 5.2", "description": "Stop here without switching, and ask me each time a message is flagged"}]})
    };
    let told = |harness: &Arc<Mutex<Harness>>| {
        harness
            .lock()
            .sent
            .iter()
            .filter(|sent| {
                sent["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("is asking in its terminal"))
            })
            .map(|sent| sent["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(5);
        h.dialog = Some(dialog(&"d".repeat(32)));
    }
    router.tick().unwrap();
    let text = told(&harness);
    assert_eq!(text.len(), 1, "{text:?}");
    assert!(
        text[0].contains("is asking in its terminal: Fable 5.2's safeguards flagged this message.")
            && text[0].contains("• Switch automatically: Continue on Opus 5.5 now")
            && text[0].contains("• Stay on Fable 5.2: Stop here without switching")
            && text[0].contains("Answer it there"),
        "{}",
        text[0]
    );
    // Each look at the same dialog tells it once.
    harness.lock().agents[0]["updated_ms"] = json!(6);
    router.tick().unwrap();
    assert_eq!(told(&harness).len(), 1);
    // Answered there, then another: told again.
    {
        let mut h = harness.lock();
        h.dialog = None;
        h.agents[0]["state"] = json!("running");
        h.agents[0]["updated_ms"] = json!(7);
    }
    assert!(harness.lock().edits.is_empty());
    router.tick().unwrap();
    assert!(router.state.topics[0].dialog.is_none());
    // Its notice no longer sends the owner to the terminal, edited once.
    router.tick().unwrap();
    {
        let h = harness.lock();
        assert_eq!(h.edits.len(), 1, "{:?}", h.edits);
        let (_, id, payload) = &h.edits[0];
        assert_eq!(h.tracked.last().map(|(_, told)| told), Some(id));
        assert_eq!(
            payload["text"],
            "What was open in OMP's terminal has closed."
        );
    }
    {
        let mut h = harness.lock();
        h.dialog = Some(dialog(&"e".repeat(32)));
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(8);
    }
    router.tick().unwrap();
    assert_eq!(told(&harness).len(), 2);
    assert_eq!(harness.lock().edits.len(), 1);
    // Another process took the conversation over, asking nothing: gone with the one that asked.
    {
        let mut h = harness.lock();
        h.dialog = None;
        h.agents[0]["process_key"] = json!("process-next");
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["updated_ms"] = json!(9);
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].dialog.is_none());
    {
        let h = harness.lock();
        assert_eq!(h.edits.len(), 2, "{:?}", h.edits);
        assert_ne!(h.edits[0].1, h.edits[1].1);
    }
    assert!(approval_calls(&harness).is_empty());
}

/// A dialog the terminal alone answers, told in a chat: the state it left.
fn told_dialog(id: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.dialog = Some(json!({"id": id, "question": "Switch model?", "options": []}));
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(5);
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].dialog.is_some());
    assert!(harness.lock().edits.is_empty());
    (directory, harness, router)
}

fn edited(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    let h = harness.lock();
    h.edits
        .iter()
        .map(|(_, _, payload)| payload["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_told_dialog_the_chat_can_answer_after_a_restart_points_to_its_card_and_is_never_said_to_have_closed()
 {
    let (directory, harness, router) = told_dialog(&"d".repeat(32));
    // Restarted, the worker reads its choices off the screen: another id, the same dialog.
    drop(router);
    let mut router = reopen(&directory, &harness);
    {
        let mut h = harness.lock();
        h.dialog = Some(json!({"id": "e".repeat(32), "question": "Switch model?",
            "options": [{"label": "Yes"}, {"label": "Cancel (Esc)"}, {"label": "Leave it"}],
            "answer": {"kind": "screen", "picks": 1}}));
        h.agents[0]["updated_ms"] = json!(6);
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(
        edited(&harness),
        ["See the newer message below for what OMP's terminal shows."]
    );
    assert_eq!(router.state.topics[0].question_menus.len(), 1);
    // Typed once and still open, it is the terminal's again: a notice of its own.
    {
        let mut h = harness.lock();
        h.dialog = Some(json!({"id": "e".repeat(32), "question": "Switch model?", "options": []}));
        h.agents[0]["updated_ms"] = json!(7);
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].dialog.is_some());
    assert_eq!(edited(&harness).len(), 1);
    // The same one under another id is told anew, still never as closed.
    {
        let mut h = harness.lock();
        h.dialog = Some(json!({"id": "f".repeat(32), "question": "Switch model?", "options": []}));
        h.agents[0]["updated_ms"] = json!(8);
    }
    router.tick().unwrap();
    assert!(!edited(&harness).iter().any(|text| text.contains("closed")));
    {
        let mut h = harness.lock();
        h.dialog = None;
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["updated_ms"] = json!(9);
    }
    router.tick().unwrap();
    assert_eq!(
        edited(&harness).last().unwrap(),
        "What was open in OMP's terminal has closed."
    );
}

#[test]
fn a_told_dialog_that_turns_out_a_panel_says_the_next_message_closes_it() {
    let (_directory, harness, mut router) = told_dialog(&"d".repeat(32));
    {
        let mut h = harness.lock();
        h.dialog = Some(
            json!({"id": "e".repeat(32), "question": "Its terminal shows /status.",
            "options": [{"label": "Dismiss (Esc)"}, {"label": "Leave it"}],
            "answer": {"kind": "screen", "picks": 0, "panel": true}}),
        );
        h.agents[0]["updated_ms"] = json!(6);
    }
    router.tick().unwrap();
    assert_eq!(
        edited(&harness),
        ["OMP's terminal showed a view that asks nothing. Your next message closes it."]
    );
    assert!(router.state.topics[0].question_menus.is_empty());
}

/// Unread, its Mod names it by its own id, and the screen gave the one told.
#[test]
fn a_told_dialog_is_neither_told_again_nor_settled_while_its_terminal_cannot_be_read() {
    for mods in [
        None,
        Some(json!({"id": "d".repeat(32), "question": "Switch model?", "options": []})),
    ] {
        let (_directory, harness, mut router) = told_dialog(&"e".repeat(32));
        let told = harness.lock().tracked.len();
        {
            let mut h = harness.lock();
            h.unread_terminals = vec!["live-a".into()];
            h.unread_dialog = mods.clone();
            h.agents[0]["updated_ms"] = json!(6);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(edited(&harness), [""; 0], "{mods:?}");
        assert_eq!(harness.lock().tracked.len(), told, "{mods:?}");
        assert_eq!(
            router.state.topics[0]
                .dialog
                .as_ref()
                .map(|told| told.id.clone()),
            Some("e".repeat(32))
        );
    }
}

/// Typed input met it, and its agent reads idle: it may still be open.
#[test]
fn a_told_dialog_has_not_closed_while_the_terminal_is_not_known_to_be_free() {
    let (_directory, harness, mut router) = told_dialog(&"d".repeat(32));
    let open = harness.lock().dialog.take();
    harness.lock().dialog_on_input = open;
    update(&mut router, &harness, 1, "/compact", false);
    router.tick().unwrap();
    for unread in [false, true] {
        {
            let mut h = harness.lock();
            h.unread_terminals = unread.then(|| "live-a".into()).into_iter().collect();
            h.agents[0]["state"] = json!("idle");
            h.agents[0]["updated_ms"] = json!(6 + i32::from(unread));
        }
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(edited(&harness), [""; 0], "unread: {unread}");
        assert!(router.state.topics[0].dialog.is_some());
    }
    {
        let mut h = harness.lock();
        h.unread_terminals.clear();
        h.dialog = None;
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(
        edited(&harness),
        ["What was open in OMP's terminal has closed."]
    );
}

#[test]
fn a_told_dialog_hidden_by_an_approval_or_an_unread_session_is_not_said_to_have_closed() {
    let (_directory, harness, mut router) = told_dialog(&"d".repeat(32));
    for (updated, state) in [(6, "approval"), (7, "unknown")] {
        {
            let mut h = harness.lock();
            h.agents[0]["state"] = json!(state);
            h.agents[0]["updated_ms"] = json!(updated);
        }
        router.tick().unwrap();
        assert!(router.state.topics[0].dialog.is_some(), "{state}");
        assert!(edited(&harness).is_empty(), "{state}");
    }
}

fn card_chat() -> (TempDir, Arc<Mutex<Harness>>, Router, Destination) {
    let (directory, harness, mut router) = fixture("input");
    {
        let mut harness = harness.lock();
        harness.question_cards = true;
        harness.holds_behind_questions = true;
    }
    pending_question(&harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    let destination = router.state.topics[0].destination.clone().unwrap();
    (directory, harness, router, destination)
}

pub(super) fn sent_prompts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    mutations(harness)
        .into_iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn the_app_holds_messages_sent_during_a_question_and_sends_them_after_it() {
    let (_directory, harness, mut router, destination) = card_chat();
    for (sequence, text) in [(1, "first held sentinel"), (2, "second held sentinel")] {
        let mut message = rich_update(sequence, destination.clone());
        message.text = Some(text.into());
        harness.lock().rich_updates.push(message);
    }
    router.tick().unwrap();
    // Held, shown waiting: neither refused, sent, nor followed by another card.
    assert!(sent_prompts(&harness).is_empty());
    assert_eq!(harness.lock().tracked.len(), 1);
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(
        !harness
            .lock()
            .acknowledgments
            .iter()
            .any(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
    );
    assert_eq!(
        harness.lock().input_deliveries,
        [
            (
                "owner-message-1".into(),
                Some(crate::app_wire::Receipt::Waiting)
            ),
            (
                "owner-message-2".into(),
                Some(crate::app_wire::Receipt::Waiting)
            ),
        ]
    );
    // Still open on the next look: still held.
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty());
    // Answered: both go, in order, once each.
    click(&harness, 3, destination, &button(&harness, "1"));
    router.tick().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(
        sent_prompts(&harness)
            .iter()
            .map(|text| text.contains("first held sentinel"))
            .eq([true, false])
    );
    assert!(sent_prompts(&harness)[1].contains("second held sentinel"));
    assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
}

#[test]
fn a_message_held_behind_a_question_is_cancelled_and_never_sent() {
    let (_directory, harness, mut router, destination) = card_chat();
    for (sequence, text) in [(1, "first held sentinel"), (2, "second held sentinel")] {
        let mut message = rich_update(sequence, destination.clone());
        message.text = Some(text.into());
        harness.lock().rich_updates.push(message);
    }
    router.tick().unwrap();
    assert_eq!(
        harness.lock().cancellables,
        ["owner-message-1", "owner-message-2"]
    );
    super::outcomes::cancel(&harness, 3, destination.clone(), "owner-message-1");
    router.tick().unwrap();
    assert_eq!(
        harness.lock().input_deliveries.last(),
        Some(&(
            "owner-message-1".into(),
            Some(crate::app_wire::Receipt::Cancelled)
        ))
    );
    assert_eq!(router.state.held_inputs.len(), 1);
    // Answered: only the one still held goes.
    click(&harness, 4, destination, &button(&harness, "1"));
    router.tick().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("second held sentinel"));
    assert!(!sent.iter().any(|text| text.contains("first held sentinel")));
    assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
}

/// What the owner's message `sequence` last showed of its delivery.
pub(super) fn last_delivery(
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
) -> Option<crate::app_wire::Receipt> {
    let id = format!("owner-message-{sequence}");
    let harness = harness.lock();
    let shown = harness.input_deliveries.iter().rev();
    shown
        .into_iter()
        .find(|(message, _)| *message == id)
        .expect("the message was shown waiting")
        .1
}

#[test]
fn a_held_message_stops_waiting_once_it_went() {
    // Text whose receipt names no read to follow, and a photo, which has none.
    let (_directory, harness, mut router, destination) = card_chat();
    {
        let mut h = harness.lock();
        h.native_images.insert("live-a".into());
        h.photos.insert("image".into(), image_bytes());
    }
    let mut text = rich_update(1, destination.clone());
    text.text = Some("held sentinel".into());
    let mut photo = rich_update(2, destination.clone());
    photo.text = Some("held photo sentinel".into());
    photo.photo = Some(vendetta_media::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    harness.lock().rich_updates.extend([text, photo]);
    router.tick().unwrap();
    for sequence in [1, 2] {
        assert_eq!(
            last_delivery(&harness, sequence),
            Some(crate::app_wire::Receipt::Waiting)
        );
    }
    click(&harness, 3, destination, &button(&harness, "1"));
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(router.held_prompts.is_empty());
    assert_eq!(sent_prompts(&harness).len(), 1);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "send_image")
    );
    // The text's delivery, then the photo's.
    assert_eq!([1, 2].map(|at| last_delivery(&harness, at)), [None, None]);
}

#[test]
fn a_message_no_longer_followed_stops_waiting() {
    let (_directory, harness, mut router, destination) = card_chat();
    // One more than the router follows: the first is let go of.
    for sequence in 1..=257 {
        router.follow_prompt(
            &destination,
            &format!("owner-message-{sequence}"),
            &json!({"prompt": format!("prompt-{sequence}"), "delivery": "waiting"}),
        );
    }
    assert_eq!(last_delivery(&harness, 1), None);
    for sequence in [2, 257] {
        assert_eq!(
            last_delivery(&harness, sequence),
            Some(crate::app_wire::Receipt::Waiting)
        );
    }
}

#[test]
fn a_held_message_refused_or_discarded_stops_waiting() {
    let fates = [false, true].map(|discarded| {
        let (_directory, harness, mut router, destination) = card_chat();
        let mut message = rich_update(1, destination.clone());
        message.text = Some("held sentinel".into());
        harness.lock().rich_updates.push(message);
        router.tick().unwrap();
        assert_eq!(
            last_delivery(&harness, 1),
            Some(crate::app_wire::Receipt::Waiting)
        );
        if discarded {
            // Another process has the conversation: what was held never goes.
            harness.lock().agents[0]["process_key"] = json!("another-process");
        } else {
            harness.lock().input_receipt = Some(
                json!({"id":"live-a","submitted":false,"rejected":true,"reason":"unavailable"}),
            );
            click(&harness, 2, destination, &button(&harness, "1"));
        }
        for _ in 0..4 {
            router.tick().unwrap();
        }
        assert!(router.held_prompts.is_empty(), "discarded: {discarded}");
        last_delivery(&harness, 1)
    });
    assert_eq!(fates, [None, Some(crate::app_wire::Receipt::Cancelled)]);
}

#[test]
fn a_chat_service_holds_messages_during_a_question_and_sends_them_after_it() {
    let (_directory, harness, mut router) = super::super::harness::platform_fixture("input", true);
    pending_question(&harness);
    router.tick().unwrap();
    let first = harness.lock().tracked.clone();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut message = rich_update(1, destination.clone());
    message.text = Some("held sentinel".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    // Held, said so, its one menu kept: never refused.
    assert!(sent_prompts(&harness).is_empty());
    assert!(
        !harness
            .lock()
            .acknowledgments
            .iter()
            .any(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
    );
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"].as_str()
            == Some("Held: it goes to the agent once the question above is answered.")
    }));
    assert_eq!(harness.lock().tracked, first);
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty());
    click(&harness, 2, destination, &button(&harness, "1"));
    router.tick().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(sent_prompts(&harness).len(), 1);
    assert!(sent_prompts(&harness)[0].contains("held sentinel"));
    assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
}

#[test]
fn a_card_is_never_posted_twice_for_one_question() {
    let (_directory, harness, mut router, destination) = card_chat();
    // Refused input (a voice note) leaves the one card on screen alone.
    let mut voice = rich_update(1, destination.clone());
    voice.voice = Some(vendetta_media::RemoteVoice {
        id: "voice".into(),
        unique_id: "voice-unique".into(),
        size: Some(10),
        duration: 1,
    });
    harness.lock().rich_updates.push(voice);
    // So does a reply that matches nothing.
    let mut stray = rich_update(2, destination);
    stray.text = Some("stray".into());
    stray.reply_to = Some("not-a-menu".into());
    harness.lock().rich_updates.push(stray);
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(native_answers(&harness).is_empty());
}

#[test]
fn other_custom_on_a_card_posts_no_prompt_and_the_reply_to_the_card_answers() {
    let (_directory, harness, mut router, destination) = card_chat();
    let card = harness.lock().tracked[0].1.clone();
    let sent = harness.lock().sent.len();
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Other / custom"),
    );
    router.tick().unwrap();
    // No "Reply to this message" prompt: the composer replies to the card.
    assert_eq!(harness.lock().sent.len(), sent);
    assert!(
        !harness
            .lock()
            .sent
            .iter()
            .any(|message| message["force_reply"] == true)
    );
    let mut reply = rich_update(2, destination);
    reply.reply_to = Some(card);
    reply.text = Some("custom via card sentinel".into());
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    let answers = native_answers(&harness);
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0]["answers"][0]["custom_input"],
        "custom via card sentinel"
    );
    assert!(sent_prompts(&harness).is_empty());
}

#[test]
fn a_reply_to_the_question_menu_is_its_custom_answer_on_every_platform() {
    for cards in [false, true] {
        let (_directory, harness, mut router) = fixture("input");
        harness.lock().question_cards = cards;
        pending_question(&harness);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let menu = harness.lock().tracked[0].1.clone();
        let mut reply = rich_update(1, destination);
        reply.reply_to = Some(menu.clone());
        reply.text = Some("typed without pressing sentinel".into());
        harness.lock().rich_updates.push(reply);
        router.tick().unwrap();
        let answers = native_answers(&harness);
        assert_eq!(answers.len(), 1, "cards: {cards}");
        assert_eq!(
            answers[0]["answers"][0]["custom_input"],
            "typed without pressing sentinel"
        );
        assert!(
            answers[0]["answers"][0]["selected_options"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            harness.lock().cleared_keyboards,
            [(router.state.topics[0].destination.clone().unwrap(), menu)]
        );
        assert!(sent_prompts(&harness).is_empty());
    }
}

fn dialog_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "answer_agent_dialog")
        .map(|(_, args)| args.clone())
        .collect()
}

/// Claude's own confirmation open in the agent's terminal, which a digit
/// there answers; on the app's devices, as `card_chat` without a question.
fn dialog_chat(dialog: Value) -> (TempDir, Arc<Mutex<Harness>>, Router, Destination) {
    let (directory, harness, mut router) = fixture("input");
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.approval_buttons = true;
        h.agents[0]["provider"] = json!("claude");
        h.dialog = Some(dialog);
    }
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    (directory, harness, router, destination)
}

pub(super) fn mods_dialog(id: &str) -> Value {
    json!({"id": id, "header": "Mods", "question": "Turn on the mods Claude writes in this session?",
           "options": [{"label": "How does this work?"}, {"label": "Turn them on"},
                       {"label": "Not now", "description": "New and changed mods load without asking the next time this session starts."}],
           "answer": {"kind": "pick"}})
}

pub(super) fn cards(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .sent
        .iter()
        .filter(|sent| sent.get("question").is_some())
        .map(|sent| sent["question"].clone())
        .collect()
}

#[test]
fn the_app_answers_a_dialog_from_its_one_live_card_and_sends_held_messages_after() {
    let (_directory, harness, mut router, destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    let shown = cards(&harness);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let card = &shown[0];
    assert_eq!(
        card["prompt"],
        "Mods\nTurn on the mods Claude writes in this session?"
    );
    let labels: Vec<_> = card["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["label"].clone())
        .collect();
    assert_eq!(
        labels,
        [
            json!("How does this work?"),
            json!("Turn them on"),
            json!("Not now")
        ]
    );
    assert_eq!(card["submits_on_pick"], true);
    // Picked or nothing: no Cancel, no Other, as the dialog takes neither.
    assert_eq!(card["actions"], json!([]), "{card}");
    // The card replaces the notice that sent the owner to the terminal.
    assert!(!harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("is asking in its terminal"))
    }));
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1, "one live card");
    // A message meanwhile waits for it.
    let mut message = rich_update(1, destination.clone());
    message.text = Some("held while the dialog is open".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty());
    click(&harness, 2, destination, &button(&harness, "3"));
    router.tick().unwrap();
    let calls = dialog_calls(&harness);
    assert_eq!(
        calls,
        [json!({"id": calls[0]["id"], "dialog_id": "d".repeat(32), "option": 2})]
    );
    assert!(native_answers(&harness).is_empty());
    // Answered as a card says, its buttons gone.
    let menus = harness.lock().tracked.clone();
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert!(
        harness
            .lock()
            .sent
            .iter()
            .any(|sent| sent["answered"]["items"][0]["choices"] == json!(["Not now"]))
    );
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().agents[0]["updated_ms"] = json!(9);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness).len(), 1);
    assert!(sent_prompts(&harness)[0].contains("held while the dialog is open"));
    assert_eq!(dialog_calls(&harness).len(), 1);
}

/// A dialog read off the terminal's screen: its numbered options, Esc, and
/// leaving it.
pub(super) fn screen_dialog(id: &str) -> Value {
    json!({"id": id, "question": "Select model",
           "options": [{"label": "Opus"}, {"label": "Haiku"}, {"label": "Cancel (Esc)"}, {"label": "Leave it"}],
           "answer": {"kind": "screen", "picks": 2}})
}

#[test]
fn a_message_a_dialog_held_waits_behind_its_card_and_leaving_it_brings_the_card_back_on_the_next() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.agents[0]["provider"] = json!("claude");
        h.dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    }
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut message = rich_update(1, destination.clone());
    message.text = Some("sent while the model picker is open".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    // Refused by the terminal, then held behind the card the dialog became.
    assert_eq!(sent_prompts(&harness).len(), 1);
    let shown = cards(&harness);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let labels: Vec<_> = shown[0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["label"].clone())
        .collect();
    assert_eq!(
        labels,
        [
            json!("Opus"),
            json!("Haiku"),
            json!("Cancel (Esc)"),
            json!("Leave it")
        ]
    );
    assert!(!harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Nothing was submitted"))
    }));
    // Left open: nothing typed, the card gone.
    click(&harness, 2, destination.clone(), &button(&harness, "4"));
    router.tick().unwrap();
    assert!(dialog_calls(&harness).is_empty());
    let sent = harness.lock().sent.clone();
    let refused = harness.lock().callbacks.clone();
    assert!(
        sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("Left it open in "))
        }),
        "{sent:#?} {refused:?}"
    );
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1, "no card while left");
    // The held message is refused again by the terminal: the card is back.
    harness.lock().dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    harness.lock().agents[0]["state"] = json!("idle");
    let held = harness.lock().dialog.take();
    router.tick().unwrap();
    harness.lock().dialog = held;
    let mut again = rich_update(3, destination);
    again.text = Some("and again".into());
    harness.lock().rich_updates.push(again);
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 2, "its buttons back");
}

#[test]
fn a_dialog_not_drawn_yet_is_not_told_as_the_terminals_once_its_card_can_show() {
    let told = |harness: &Arc<Mutex<Harness>>| {
        harness.lock().sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.contains("is asking in its terminal"))
        })
    };
    let (_directory, harness, mut router) = super::super::harness::platform_fixture("input", true);
    router.dialog_drawn_wait = std::time::Duration::from_secs(3600);
    // Told by the bridge before its terminal draws it: no answer yet.
    let mut early = mods_dialog(&"d".repeat(32));
    early.as_object_mut().unwrap().remove("answer");
    harness.lock().dialog = Some(early.clone());
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(!told(&harness));
    // Drawn: read off the screen, its card shows, and nothing else.
    harness.lock().dialog = Some(screen_dialog(&"e".repeat(32)));
    router.tick().unwrap();
    assert!(!told(&harness));
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("4. Leave it"))
    }));
    // One no card ever shows is told once its wait is over.
    let (_directory, harness, mut router) = super::super::harness::platform_fixture("input", true);
    router.dialog_drawn_wait = std::time::Duration::from_secs(3600);
    harness.lock().dialog = Some(early);
    router.tick().unwrap();
    assert!(!told(&harness));
    router.dialog_drawn_wait = std::time::Duration::ZERO;
    router.tick().unwrap();
    assert!(told(&harness));
}

#[test]
fn a_picker_only_codexs_screen_shows_becomes_a_card_and_holds_messages_until_it_closes() {
    let (_directory, harness, mut router) = super::super::harness::platform_fixture("idle", true);
    harness.lock().agents[0]["provider"] = json!("codex");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    // Nothing is read off its screen until its terminal holds a message.
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "read_agent_dialog")
    );
    harness.lock().dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    let mut message = rich_update(1, destination.clone());
    message.text = Some("sent while the model picker is open".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness).len(), 1);
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("3. Cancel (Esc)"))
    }));
    let mut again = rich_update(2, destination);
    again.text = Some("second while it is open".into());
    harness.lock().rich_updates.push(again);
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness).len(), 1, "held behind the card");
    // Closed in the terminal: both go, in order.
    harness.lock().dialog = None;
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[1].contains("sent while the model picker is open"));
    assert!(sent[2].contains("second while it is open"));
}

/// Codex has no bridge for its questions: its terminal shows them, for the
/// owner to answer from the chat as any dialog there.
#[test]
fn a_question_codex_asks_in_its_terminal_is_a_card_and_messages_wait_for_its_answer() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.agents[0]["provider"] = json!("codex");
    }
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.dialog_drawn_wait = std::time::Duration::from_secs(3600);
    let bridgeless = |harness: &Arc<Mutex<Harness>>| {
        let said = sent_texts(harness);
        said.iter()
            .any(|text| text.contains("no active native question bridge"))
    };
    // Told by its hook before its terminal draws it.
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("input");
        h.agents[0]["question_pending"] = json!(true);
        h.agents[0]["updated_ms"] = json!(5);
    }
    router.tick().unwrap();
    assert!(cards(&harness).is_empty() && !bridgeless(&harness));
    {
        let mut h = harness.lock();
        h.dialog = Some(screen_dialog(&"e".repeat(32)));
        h.question_call = Some("kcall".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1);
    // By it the apps know the card's row in the message log.
    let sent = harness.lock().sent.clone();
    let card = sent.iter().find(|sent| sent.get("question").is_some());
    assert_eq!(card.unwrap()["call"], "kcall");
    let mut message = rich_update(1, destination.clone());
    message.text = Some("sent while it asks".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty(), "it waits");
    // It asks another at once, which its state does not tell.
    harness.lock().next_dialog = Some(screen_dialog(&"f".repeat(32)));
    click(&harness, 2, destination, &button(&harness, "2"));
    router.tick().unwrap();
    assert_eq!(dialog_calls(&harness)[0]["option"], 1);
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 2);
    assert!(
        sent_prompts(&harness).is_empty(),
        "it waits for this one too"
    );
    // Answered in the terminal, and gone before it was looked at again.
    {
        let mut h = harness.lock();
        h.dialog = None;
        h.agents[0]["question_pending"] = json!(false);
        h.agents[0]["updated_ms"] = json!(9);
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("sent while it asks"));
    assert!(!bridgeless(&harness));
    // One no terminal of its shows is told of, once.
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("input");
        h.agents[0]["question_pending"] = json!(true);
        h.agents[0]["updated_ms"] = json!(12);
    }
    router.tick().unwrap();
    assert!(!bridgeless(&harness));
    router.dialog_drawn_wait = std::time::Duration::ZERO;
    router.tick().unwrap();
    assert!(bridgeless(&harness));
}

#[test]
fn a_card_stays_while_its_terminal_cannot_be_read_and_goes_once_it_shows_no_dialog() {
    let (_directory, harness, mut router) = fixture("idle");
    // Codex's state never tells of a dialog: only its screen does.
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.agents[0]["provider"] = json!("codex");
    }
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    let cleared = harness.lock().cleared_keyboards.len();
    let mut message = rich_update(1, destination.clone());
    message.text = Some("sent while it is open".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1, "its card");
    harness.lock().unread_terminals = vec!["live-a".into()];
    let mut again = rich_update(2, destination.clone());
    again.text = Some("sent while it is unread".into());
    harness.lock().rich_updates.push(again);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(
        harness.lock().cleared_keyboards.len(),
        cleared,
        "it keeps its buttons"
    );
    assert!(router.state.topics[0].question_pending);
    assert_eq!(sent_prompts(&harness).len(), 1, "held behind it");
    // An answer meanwhile types nothing, says why, and leaves the card.
    harness.lock().dialog_receipt = Some(
        json!({"id": "live-a", "answered": false, "rejected": true, "reason": "screen_unread"}),
    );
    click(&harness, 3, destination, &button(&harness, "1"));
    router.tick().unwrap();
    let said = format!("{:?}", harness.lock().callbacks);
    assert!(
        said.contains("could not read the agent's terminal"),
        "{said}"
    );
    assert_eq!(harness.lock().cleared_keyboards.len(), cleared);
    // Read again and closed: the card goes, the messages follow.
    harness.lock().unread_terminals.clear();
    harness.lock().dialog = None;
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(!router.state.topics[0].question_pending);
    assert_eq!(harness.lock().cleared_keyboards.len(), cleared + 1);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[2].contains("sent while it is unread"));
}

#[test]
fn a_message_goes_to_the_worker_though_the_terminal_cannot_be_read() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().unread_terminals = vec!["live-a".into()];
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness).len(), 1);
    // What the worker refuses it for is what the owner reads.
    harness.lock().input_receipt = Some(
        json!({"id": "live-a", "submitted": false, "rejected": true, "reason": "screen_unread"}),
    );
    update(&mut router, &harness, 2, "again", false);
    router.tick().unwrap();
    let sent = sent_texts(&harness);
    assert!(
        sent.iter()
            .any(|text| text.contains("could not read the agent's terminal")),
        "{sent:?}"
    );
}

#[test]
fn a_chat_whose_agent_cannot_be_read_never_holds_back_the_others_messages() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut other = agent("idle");
    other["id"] = json!("live-b");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    harness.lock().agents.push(other);
    router.tick().unwrap();
    let topics: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| {
            (
                topic.conversation_key.clone(),
                topic.process_key.clone(),
                topic.destination.clone().unwrap(),
            )
        })
        .collect();
    assert_eq!(topics.len(), 2);
    for (sequence, (key, process, destination)) in topics.into_iter().enumerate() {
        let mut update = rich_update(sequence as i64 + 1, destination);
        update.text = Some(format!("for {key}"));
        assert!(router.hold_input(&update, &key, &process, "").unwrap());
    }
    for failing in ["live-a", "live-b"] {
        harness.lock().failing_reads = vec![failing.into()];
        router.retry_held_prompts().unwrap();
    }
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 2, "{sent:?}");
}

#[test]
fn a_reply_to_a_dialogs_card_picks_the_option_it_names_or_is_the_text_its_field_takes() {
    let (_directory, harness, mut router, destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    let card = harness.lock().tracked[0].1.clone();
    let mut reply = rich_update(1, destination);
    reply.reply_to = Some(card);
    reply.text = Some("turn them on".into());
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert_eq!(dialog_calls(&harness)[0]["option"], 1);

    let field = json!({"id": "e".repeat(32), "header": "calendar", "question": "Name the event · Name",
                       "options": [{"label": "Decline"}], "answer": {"kind": "text"}});
    let (_directory, harness, mut router, destination) = dialog_chat(field);
    let shown = cards(&harness);
    let actions: Vec<_> = shown[0]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["text"].clone())
        .collect();
    assert_eq!(actions, [json!("Other / custom")]);
    let card = harness.lock().tracked[0].1.clone();
    let mut reply = rich_update(1, destination);
    reply.reply_to = Some(card);
    reply.text = Some("Team offsite".into());
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    let calls = dialog_calls(&harness);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["text"], "Team offsite");
    assert!(calls[0].get("option").is_none());
}

#[test]
fn a_dialog_answered_in_the_terminal_closes_its_card_and_one_that_stays_open_is_the_terminals() {
    let (_directory, harness, mut router, _destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    {
        let mut h = harness.lock();
        h.dialog = None;
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["updated_ms"] = json!(9);
    }
    router.tick().unwrap();
    let menus = harness.lock().tracked.clone();
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert!(dialog_calls(&harness).is_empty());

    // Typed, not seen closing: told so, its card gone, never typed again from here.
    let (_directory, harness, mut router, destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    harness.lock().dialog_receipt = Some(
        json!({"id": harness.lock().agents[0]["id"], "answered": false, "reason": "not_closed"}),
    );
    click(&harness, 1, destination.clone(), &button(&harness, "2"));
    router.tick().unwrap();
    assert_eq!(dialog_calls(&harness).len(), 1);
    assert!(
        harness
            .lock()
            .sent
            .iter()
            .any(|sent| sent["text"].as_str().is_some_and(|text| {
                text.contains("typed your answer into")
                    && text.contains("did not see the dialog close. Check the terminal.")
            }))
    );
    let menus = harness.lock().tracked.clone();
    assert_eq!(harness.lock().cleared_keyboards, menus);
    // The worker now reads it as the terminal's alone, as a notice.
    {
        let mut h = harness.lock();
        h.dialog
            .as_mut()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("answer");
        h.agents[0]["updated_ms"] = json!(10);
    }
    router.tick().unwrap();
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("is asking in its terminal"))
    }));

    // Refused, nothing typed: said so, and the card stays the dialog's.
    let (_directory, harness, mut router, destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    harness.lock().dialog_receipt = Some(
        json!({"id": harness.lock().agents[0]["id"], "answered": false, "rejected": true, "reason": "not_on_screen"}),
    );
    click(&harness, 1, destination, &button(&harness, "1"));
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("Nothing was answered")),
        "{:?}",
        harness.lock().callbacks
    );
    assert_eq!(
        router.state.topics[0].question_id.as_deref(),
        Some("d".repeat(32).as_str())
    );
}

#[test]
fn a_chat_service_shows_a_dialog_with_its_buttons_too() {
    let (_directory, harness, mut router) = super::super::harness::platform_fixture("input", true);
    harness.lock().dialog = Some(mods_dialog(&"d".repeat(32)));
    router.tick().unwrap();
    let sent = harness.lock().sent.clone();
    assert!(
        sent.iter().any(|sent| {
            sent["reply_markup"]["inline_keyboard"].is_array()
                && sent["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("3. Not now"))
        }),
        "{sent:#?}"
    );
    assert!(!sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("is asking in its terminal"))
    }));
}

#[test]
fn a_refused_approval_says_why_it_can_no_longer_be_answered() {
    use crate::app_wire::{Answerable, UnanswerableReason};
    for (reason, expected, notice) in [
        (
            "exited",
            Answerable::message(UnanswerableReason::Exited),
            "Send a message",
        ),
        (
            "closed",
            Answerable::no_longer(UnanswerableReason::Closed),
            "closed or changed in the agent's terminal",
        ),
        (
            "unreachable",
            Answerable::no_longer(UnanswerableReason::Unreachable),
            "cannot reach the agent's session",
        ),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        router.tick().unwrap();
        let menu = harness.lock().tracked[0].1.clone();
        harness.lock().approval_receipt =
            Some(json!({"id": "live-a", "answered": false, "rejected": true, "reason": reason}));
        let destination = router.state.topics[0].destination.clone().unwrap();
        click(&harness, 1, destination, &button(&harness, "Allow once"));
        router.tick().unwrap();
        assert_eq!(harness.lock().unanswerable, [(menu, expected)], "{reason}");
        assert!(
            harness
                .lock()
                .callbacks
                .iter()
                .any(|(_, text)| text.contains(notice) && text.contains("Nothing was sent")),
            "{reason}: {:?}",
            harness.lock().callbacks
        );
        // Said as a refusal, never as a success.
        assert!(
            harness
                .lock()
                .refusals
                .iter()
                .any(|text| text.contains(notice)),
            "{reason}"
        );
    }
}

/// A plan whose dialog the agent's screen does not show stays open, and so does its card.
#[test]
fn an_approval_whose_answer_alone_was_refused_keeps_its_buttons() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    harness.lock().approval_receipt =
        Some(json!({"id": "live-a", "answered": false, "rejected": true, "reason": "invalid"}));
    let destination = router.state.topics[0].destination.clone().unwrap();
    let allow = button(&harness, "Allow once");
    click(&harness, 1, destination.clone(), &allow);
    router.tick().unwrap();
    assert!(harness.lock().unanswerable.is_empty());
    assert!(
        harness
            .lock()
            .refusals
            .iter()
            .any(|text| text.contains("not on the agent's screen"))
    );
    harness.lock().approval_receipt = None;
    click(&harness, 2, destination, &allow);
    router.tick().unwrap();
    assert_eq!(approval_calls(&harness).len(), 2);
    assert!(router.state.topics[0].approvals.is_empty());
}

#[test]
fn a_restarted_agent_retires_what_the_process_before_asked() {
    use crate::app_wire::{Answerable, UnanswerableReason};
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let menus: Vec<String> = harness
        .lock()
        .tracked
        .iter()
        .map(|(_, id)| id.clone())
        .collect();
    assert!(!menus.is_empty());
    {
        let mut harness = harness.lock();
        harness.agents[0]["process_key"] = json!("replacement-process");
        harness.agents[0]["id"] = json!("replacement-handle");
    }
    let _ = router.tick();
    let restarted = Answerable::no_longer(UnanswerableReason::Restarted);
    let unanswerable = harness.lock().unanswerable.clone();
    assert_eq!(
        unanswerable,
        menus
            .iter()
            .map(|menu| (menu.clone(), restarted.clone()))
            .collect::<Vec<_>>()
    );
    assert!(router.state.topics[0].question_menus.is_empty());
}

#[test]
fn an_exited_agents_approval_is_answered_by_a_message() {
    use crate::app_wire::{Answerable, ApprovalDecision, UnanswerableReason};
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    let menu = harness.lock().tracked[0].1.clone();
    {
        let mut harness = harness.lock();
        let mut entry = harness.agents[0].clone();
        harness.agents.clear();
        entry["exited"] = json!(true);
        harness.history = vec![entry];
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert!(router.state.topics[0].approvals.is_empty());
    assert_eq!(
        harness.lock().unanswerable,
        [(
            menu.clone(),
            Answerable::message(UnanswerableReason::Exited)
        )]
    );
    assert_eq!(harness.lock().settled, [(menu, ApprovalDecision::Closed)]);
}

#[test]
fn a_dialog_claude_asks_again_in_place_of_the_answered_one_is_a_new_card() {
    let (_directory, harness, mut router, destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1);
    click(&harness, 2, destination, &button(&harness, "1"));
    router.tick().unwrap();
    assert_eq!(dialog_calls(&harness).len(), 1);
    // "How does this work?" closes it and Claude asks again at once: still
    // waiting on the owner, the listing changed only in its time.
    {
        let mut h = harness.lock();
        h.dialog = Some(mods_dialog(&"e".repeat(32)));
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(9);
    }
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 2, "{:?}", sent_text(&harness));
}

#[test]
fn a_dialog_change_a_listing_read_outside_its_event_saw_still_shows() {
    let (_directory, harness, mut router, _destination) = dialog_chat(mods_dialog(&"d".repeat(32)));
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 1);
    // Claude asks again; the press's own listing sees it before its event.
    {
        let mut h = harness.lock();
        h.dialog = Some(mods_dialog(&"e".repeat(32)));
        h.agents[0]["updated_ms"] = json!(9);
    }
    router.discover().unwrap();
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(cards(&harness).len(), 2, "{:?}", sent_text(&harness));
}

/// Reopens the router as after a restart, the transport still showing
/// (`Some(true)`), having lost (`Some(false)`), or not saying (`None`) what it sent.
fn restarted(
    directory: &TempDir,
    harness: &Arc<Mutex<Harness>>,
    router: Router,
    shown: Option<bool>,
) -> Router {
    drop(router);
    let sent: Vec<String> = harness
        .lock()
        .tracked
        .iter()
        .map(|(_, id)| id.clone())
        .chain(["another".into()])
        .collect();
    harness.lock().shown = shown.map(|kept| sent.into_iter().filter(|_| kept).collect());
    reopen(directory, harness)
}

#[test]
fn an_open_approval_whose_card_a_restart_lost_is_shown_again_once_and_answered_there() {
    for (shown, again) in [(None, false), (Some(false), true), (Some(true), false)] {
        let (directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        router.tick().unwrap();
        let mut router = restarted(&directory, &harness, router, shown);
        router.tick().unwrap();
        router.tick().unwrap();
        let cards = harness.lock().tracked.len();
        assert_eq!(cards, if again { 2 } else { 1 }, "{shown:?}");
        // No notice sends the owner to the terminal instead.
        assert_eq!(router.state.topics[0].state, Some(AgentState::Approval));
        assert!(!sends_to_the_terminal(&harness), "{shown:?}");
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = button(&harness, "Allow once");
        click(&harness, 1, destination, &data);
        router.tick().unwrap();
        assert_eq!(approval_calls(&harness).len(), 1, "{shown:?}");
        assert_eq!(approval_calls(&harness)[0]["allow"], true);
    }
}

#[test]
fn an_approval_that_closed_during_a_restart_gets_no_card() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("idle");
        harness.approvals.clear();
    }
    let mut router = restarted(&directory, &harness, router, Some(false));
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    assert!(router.state.topics[0].approvals.is_empty());
}

fn sends_to_the_terminal(harness: &Arc<Mutex<Harness>>) -> bool {
    harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("approve only in its provider terminal"))
    })
}

#[test]
fn a_notice_of_what_an_agent_waits_on_that_a_restart_lost_is_told_again_once() {
    for (shown, again) in [(None, false), (Some(false), true), (Some(true), false)] {
        // An approval whose call cannot be read has a notice, no card.
        let (directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        harness.lock().agents[0]["state"] = json!("approval");
        router.tick().unwrap();
        assert!(sends_to_the_terminal(&harness));
        let before = harness.lock().sent.len();
        let mut router = restarted(&directory, &harness, router, shown);
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(
            harness.lock().sent.len() - before,
            usize::from(again),
            "{shown:?}"
        );

        // A dialog only the terminal answers.
        let (directory, harness, router) = told_dialog(&"d".repeat(32));
        let before = harness.lock().sent.len();
        let mut router = restarted(&directory, &harness, router, shown);
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(
            harness.lock().sent.len() - before,
            usize::from(again),
            "{shown:?}"
        );
        assert!(router.state.topics[0].dialog.is_some());
    }
}
