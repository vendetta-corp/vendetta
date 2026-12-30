//! What asks the owner and may not have arrived is shown again, and only the
//! newest card of it answers.

use super::question_menus::{approval_calls, open_approval, screen_dialog, sent_prompts};
use super::*;
use crate::router::notices::{AGAIN, OLDER};

type Chat = (TempDir, Arc<Mutex<Harness>>, Router);

/// The next `count` sends get no answer: whether they arrived is not known.
fn lose(harness: &Arc<Mutex<Harness>>, router: &mut Router, count: usize) {
    for _ in 0..count {
        lose_next(harness);
        router.all_due_again();
        router.tick().unwrap();
        // Not again before its time.
        let attempts = harness.lock().send_attempts;
        router.tick().unwrap();
        assert_eq!(harness.lock().send_attempts, attempts);
    }
}

fn lose_next(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    harness.fail_send_at = Some(harness.send_attempts + 1);
}

fn again(router: &mut Router) {
    router.all_due_again();
    router.tick().unwrap();
    // What is confirmed is not shown a third time.
    router.all_due_again();
    router.tick().unwrap();
}

/// How often `what` was said, and how often as shown again.
fn told(harness: &Arc<Mutex<Harness>>, what: &str) -> (usize, usize) {
    let said = sent_texts(harness);
    let said: Vec<_> = said.iter().filter(|text| text.contains(what)).collect();
    let marked = said
        .iter()
        .filter(|text| text.starts_with(AGAIN.trim_end()));
    (said.len(), marked.count())
}

/// A press of `data` on the message `id`.
fn press(harness: &Arc<Mutex<Harness>>, router: &mut Router, sequence: i64, data: &str, id: &str) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut update = rich_update(sequence, destination);
    update.message_id = None;
    update.callback = Some(crate::Callback {
        id: format!("press-{sequence}"),
        data: data.into(),
        message_id: id.into(),
    });
    harness.lock().rich_updates.push(update);
    let _ = router.tick();
}

fn newest(harness: &Arc<Mutex<Harness>>) -> String {
    harness.lock().tracked.last().unwrap().1.clone()
}

fn last_answer(harness: &Arc<Mutex<Harness>>) -> String {
    let harness = harness.lock();
    harness.callbacks.last().cloned().unwrap_or_default().1
}

fn decisions(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness.lock().secret_decisions.clone()
}

fn asks(what: &str, telegram: bool) -> (Chat, &'static str) {
    let (directory, harness, mut router) = platform_fixture("idle", telegram);
    if what == "dialog card" {
        harness.lock().agents[0]["provider"] = json!("claude");
    }
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    let text = open(&harness, &mut router, what);
    ((directory, harness, router), text)
}

/// Opens what asks, and what its text says.
fn open(harness: &Arc<Mutex<Harness>>, router: &mut Router, what: &str) -> &'static str {
    let state = |state: &str| harness.lock().agents[0]["state"] = json!(state);
    match what {
        "question" => {
            state("input");
            pending_question(harness);
            "Confidential question sentinel"
        }
        "question for the terminal" => {
            state("input");
            harness.lock().agents[0]["question_pending"] = json!(true);
            "Agent has a structured question"
        }
        "dialog" => {
            state("input");
            harness.lock().dialog =
                Some(json!({"id": "d".repeat(32), "question": "Switch model?", "options": []}));
            "Switch model?"
        }
        "dialog card" => {
            state("input");
            harness.lock().dialog = Some(screen_dialog(&"e".repeat(32)));
            "Select model"
        }
        "approval" => {
            harness.lock().approval_buttons = true;
            open_approval(harness, &"a".repeat(32));
            "Approval needed"
        }
        "approval no card shows" => {
            harness.lock().approval_buttons = true;
            state("approval");
            "Agent needs approval"
        }
        "approval text" => {
            state("approval");
            "Agent needs approval"
        }
        "secret" => {
            open_secret(harness, router, "r1");
            "gh release"
        }
        _ => unreachable!(),
    }
}

fn open_secret(harness: &Arc<Mutex<Harness>>, router: &mut Router, id: &str) {
    let request = secrets::tests::request(id, "Release", "publish", "gh release");
    let mut request = serde_json::to_value(request).unwrap();
    request["expires_ms"] = json!(4_000_000_000_000_u64);
    harness.lock().secret_requests = vec![request];
    router.secrets.due = true;
}

fn close(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["question_pending"] = json!(false);
        h.questions.clear();
        h.approvals.clear();
        h.dialog = None;
        h.secret_requests.clear();
    }
    router.secrets.due = true;
}

const ALL: [&str; 8] = [
    "question",
    "question for the terminal",
    "dialog",
    "dialog card",
    "approval",
    "approval text",
    "approval no card shows",
    "secret",
];

#[test]
fn what_asks_the_owner_is_shown_again_until_it_arrives() {
    for telegram in [true, false] {
        for what in ALL {
            let ((_directory, harness, mut router), text) = asks(what, telegram);
            lose(&harness, &mut router, 2);
            assert_eq!(told(&harness, text), (0, 0), "{what} telegram={telegram}");
            again(&mut router);
            assert_eq!(told(&harness, text), (1, 1), "{what} telegram={telegram}");
        }
    }
}

#[test]
fn what_arrived_at_once_is_shown_once_and_unmarked() {
    for telegram in [true, false] {
        for what in ALL {
            let ((_directory, harness, mut router), text) = asks(what, telegram);
            router.tick().unwrap();
            again(&mut router);
            assert_eq!(told(&harness, text), (1, 0), "{what} telegram={telegram}");
        }
    }
}

#[test]
fn what_closed_is_not_shown_again() {
    for what in ALL {
        let ((_directory, harness, mut router), text) = asks(what, true);
        lose(&harness, &mut router, 1);
        close(&harness, &mut router);
        router.tick().unwrap();
        again(&mut router);
        assert_eq!(told(&harness, text), (0, 0), "{what}");
        assert!(router.state.unseen.is_empty(), "{what}");
    }
}

/// Lost before a restart, or cut off by it.
#[test]
fn what_asks_the_owner_is_shown_again_after_a_restart() {
    for what in ALL {
        let ((directory, harness, mut router), text) = asks(what, true);
        lose(&harness, &mut router, 1);
        drop(router);
        let stored = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!stored.contains(text), "{what}");
        let mut router = reopen(&directory, &harness);
        router.configure_secret_approvals(true);
        router.secrets.due = true;
        router.tick().unwrap();
        again(&mut router);
        assert_eq!(told(&harness, text), (1, 1), "{what}");
    }
}

#[test]
fn the_wait_doubles_to_an_hour_and_stays_there() {
    let ((_directory, harness, mut router), _) = asks("question", true);
    let mut waits = Vec::new();
    for _ in 0..11 {
        lose(&harness, &mut router, 1);
        waits.push(router.next_wait().as_secs_f64().round() as u64);
    }
    assert_eq!(
        waits,
        [15, 30, 60, 120, 240, 480, 960, 1920, 3600, 3600, 3600]
    );
}

/// What they write may wait for the answer: it is there at once.
#[test]
fn an_owner_who_writes_has_it_at_once() {
    let ((_directory, harness, mut router), text) = asks("question", true);
    lose(&harness, &mut router, 5);
    update(&mut router, &harness, 1, "waits", false);
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(told(&harness, text), (1, 1));
    assert!(sent_prompts(&harness).is_empty());
}

#[test]
fn the_agents_reply_shows_though_a_notice_before_it_was_lost() {
    for telegram in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        lose_next(&harness);
        update(&mut router, &harness, 1, "/help", false);
        router.tick().unwrap();
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "the reply")], false),
        );
        router.tick().unwrap();
        assert_eq!(told(&harness, "the reply"), (1, 0), "telegram={telegram}");
        assert_eq!(told(&harness, "/status").0, 0, "a notice is not repeated");
    }
}

/// Shows the question's card again, as if its send had not been confirmed.
fn unconfirm_question(router: &mut Router) {
    router.state.topics[0].question_menus.clear();
    let key = router.state.topics[0].conversation_key.clone();
    router.unannounced.insert(key);
}

/// The card whose confirmation was lost did arrive: once a newer one is shown,
/// its buttons do nothing. After a restart too, as buttons read the same then.
#[test]
fn only_the_newest_card_of_a_question_answers() {
    for restart in [false, true] {
        let ((directory, harness, mut router), _) = asks("question", true);
        router.tick().unwrap();
        let older = (button(&harness, "1"), newest(&harness));
        if restart {
            drop(router);
            router = reopen(&directory, &harness);
        }
        unconfirm_question(&mut router);
        router.tick().unwrap();
        let (data, id) = (button(&harness, "1"), newest(&harness));
        assert_ne!(id, older.1);
        press(&harness, &mut router, 1, &older.0, &older.1);
        assert_eq!(last_answer(&harness), OLDER);
        assert!(native_answers(&harness).is_empty());
        press(&harness, &mut router, 2, &data, &id);
        press(&harness, &mut router, 3, &data, &id);
        press(&harness, &mut router, 4, &older.0, &older.1);
        assert_eq!(native_answers(&harness).len(), 1, "restart={restart}");
    }
}

/// The only card there is answers, though its send was not confirmed: once.
#[test]
fn a_question_answers_on_the_one_card_that_arrived() {
    let ((_directory, harness, mut router), text) = asks("question", true);
    router.tick().unwrap();
    let card = (button(&harness, "1"), newest(&harness));
    unconfirm_question(&mut router);
    lose_next(&harness);
    router.tick().unwrap();
    press(&harness, &mut router, 1, &card.0, &card.1);
    press(&harness, &mut router, 2, &card.0, &card.1);
    assert_eq!(native_answers(&harness).len(), 1);
    close(&harness, &mut router);
    again(&mut router);
    assert_eq!(told(&harness, text).1, 0);
}

#[test]
fn an_older_card_answers_no_other_question() {
    let ((_directory, harness, mut router), _) = asks("question", true);
    router.tick().unwrap();
    let older = (button(&harness, "1"), newest(&harness));
    {
        let mut h = harness.lock();
        let other = json!({"id": "f".repeat(32), "questions": [{"id": "other",
            "question": "Another", "options": [{"label": "X"}, {"label": "Y"}], "custom": true}]});
        h.questions.insert("live-a".into(), other);
    }
    router.tick().unwrap();
    press(&harness, &mut router, 1, &older.0, &older.1);
    assert!(native_answers(&harness).is_empty());
    let (data, id) = (button(&harness, "1"), newest(&harness));
    press(&harness, &mut router, 2, &data, &id);
    let answers = native_answers(&harness);
    assert_eq!(answers.len(), 1);
    assert!(answers[0].to_string().contains(&"f".repeat(32)));
}

/// An approval's buttons are of one card of one approval. Only the owner
/// decides: an older card decides nothing, that one's or another's.
#[test]
fn an_older_card_decides_no_approval() {
    for telegram in [true, false] {
        let ((_directory, harness, mut router), _) = asks("approval", telegram);
        router.tick().unwrap();
        let older = (button(&harness, "Allow once"), newest(&harness));
        // As if that send had not been confirmed.
        router.state.topics[0].approvals.clear();
        lose_next(&harness);
        router.tick().unwrap();
        press(&harness, &mut router, 1, &older.0, &older.1);
        assert_eq!(last_answer(&harness), OLDER, "none is confirmed");
        assert!(approval_calls(&harness).is_empty());
        // The press brought the newest one.
        router.tick().unwrap();
        press(&harness, &mut router, 2, &older.0, &older.1);
        assert_eq!(last_answer(&harness), OLDER, "a newer one is shown");
        assert!(approval_calls(&harness).is_empty());
        // Another approval opened in its place.
        open_approval(&harness, &"b".repeat(32));
        router.tick().unwrap();
        press(&harness, &mut router, 3, &older.0, &older.1);
        assert!(approval_calls(&harness).is_empty());
        let (data, id) = (button(&harness, "Allow once"), newest(&harness));
        assert_ne!(id, older.1);
        press(&harness, &mut router, 4, &data, &id);
        press(&harness, &mut router, 5, &data, &id);
        let calls = approval_calls(&harness);
        assert_eq!(calls.len(), 1, "telegram={telegram}");
        assert!(calls[0].to_string().contains(&"b".repeat(32)));
    }
}

#[test]
fn an_older_card_of_a_closed_approval_says_so() {
    let ((_directory, harness, mut router), _) = asks("approval", true);
    router.tick().unwrap();
    let card = (button(&harness, "Allow once"), newest(&harness));
    close(&harness, &mut router);
    router.tick().unwrap();
    press(&harness, &mut router, 1, &card.0, &card.1);
    assert_eq!(
        last_answer(&harness),
        "This approval is no longer open. Nothing was sent."
    );
    assert!(approval_calls(&harness).is_empty());
}

#[test]
fn an_older_card_decides_no_secret_request() {
    let ((_directory, harness, mut router), _) = asks("secret", true);
    router.tick().unwrap();
    let older = (button(&harness, "Deny"), newest(&harness));
    router.state.secret_cards.clear();
    router.secrets.due = true;
    lose_next(&harness);
    router.tick().unwrap();
    press(&harness, &mut router, 1, &older.0, &older.1);
    assert_eq!(last_answer(&harness), OLDER);
    router.tick().unwrap();
    open_secret(&harness, &mut router, "r2");
    router.tick().unwrap();
    press(&harness, &mut router, 2, &older.0, &older.1);
    assert_eq!(last_answer(&harness), OLDER);
    assert!(decisions(&harness).is_empty());
    let (data, id) = (button(&harness, "Deny"), newest(&harness));
    press(&harness, &mut router, 3, &data, &id);
    let decided = decisions(&harness);
    assert_eq!(decided.len(), 1);
    assert_eq!(decided[0]["request"], "r2");
}

/// The first message to a new topic waits for its menu, whatever became of it.
#[test]
fn a_first_message_is_kept_though_its_menu_was_lost() {
    let (_directory, harness, mut router) = session_fixture();
    let destination = destination(Some("fresh-topic"));
    let write = |sequence, text: &str| {
        let mut update = rich_update(sequence, destination.clone());
        update.text = Some(text.into());
        harness.lock().rich_updates.push(update);
    };
    let menus = |harness: &Arc<Mutex<Harness>>| told(harness, "choose a project");
    lose_next(&harness);
    write(1, "first prompt");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(menus(&harness), (0, 0));
    // Told that this one goes nowhere, the owner has the menu to choose on.
    write(2, "second prompt");
    router.tick().unwrap();
    assert_eq!(told(&harness, "Use its buttons").0, 1);
    assert_eq!(menus(&harness), (1, 1));
    for label in ["existing", "OMP", "Existing environment", "Start"] {
        let click = wizard_click(&harness, destination.clone(), label);
        router.handle(&click).unwrap();
    }
    {
        let mut agent = agent("idle");
        for (field, value) in [
            ("id", "auto-agent"),
            ("process_key", "auto-process"),
            ("conversation_key", "auto-conversation"),
            ("tmux_session_id", "$7"),
            ("window", "@9"),
            ("pane", "%12"),
            ("launch_token", "launch-exact"),
            ("server_key", "server-exact"),
        ] {
            agent[field] = json!(value);
        }
        harness.lock().agents = vec![agent];
    }
    // Whether to send it is asked again too, and it is sent once.
    let confirm = "Use your first message as the initial prompt?";
    for _ in 0..3 {
        lose_next(&harness);
        router.tick().unwrap();
        if router.state.session_launches[0].completed.is_some() {
            break;
        }
    }
    router.tick().unwrap();
    assert_eq!(told(&harness, confirm).0, 0);
    router.menus_due_again();
    router.tick().unwrap();
    router.menus_due_again();
    router.tick().unwrap();
    assert_eq!(told(&harness, confirm), (1, 1));
    let yes = wizard_click(&harness, destination.clone(), "Yes");
    router.handle(&yes).unwrap();
    let _ = router.handle(&yes);
    assert_eq!(sent_prompts(&harness), ["first prompt"]);
}

#[test]
fn a_lost_session_menu_comes_again_by_itself() {
    let (_directory, harness, mut router) = session_fixture();
    let mut first = rich_update(1, destination(Some("fresh-topic")));
    first.text = Some("first prompt".into());
    lose_next(&harness);
    router.handle(&first).unwrap();
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    for _ in 0..2 {
        router.menus_due_again();
        router.tick().unwrap();
    }
    assert_eq!(told(&harness, "choose a project"), (1, 1));
}

/// The `notices` an earlier version left on disk hold nothing and are gone.
#[test]
fn a_state_with_notices_of_before_loads() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let destination = state["topics"][0]["destination"].clone();
    state["notices"] = json!([{"destination": destination, "chunk": 0}]);
    fs::write(&path, state.to_string()).unwrap();
    let mut router = reopen(&directory, &harness);
    update(&mut router, &harness, 1, "next prompt", false);
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness), ["next prompt"]);
    // An older version still finds the field.
    assert_eq!(on_disk(&path)["notices"], json!([]));
}

/// Reads of the secret requests in ten ticks.
fn secret_reads(harness: &Arc<Mutex<Harness>>, router: &mut Router) -> usize {
    let before = harness.lock().secret_reads.len();
    for _ in 0..10 {
        router.tick().unwrap();
    }
    harness.lock().secret_reads.len() - before
}

/// The computer of a lost card is away: its time to be shown passes, and the
/// requests are not read each tick for it.
#[test]
fn a_lost_secret_card_of_a_silent_computer_is_not_read_for_each_tick() {
    const WORKER: &str = "00112233aabbccdd";
    let ((_directory, harness, mut router), text) = asks("secret", true);
    let id = vendetta_protocol::worker_prompt(WORKER, "r-0011223344556677");
    open_secret(&harness, &mut router, &id);
    lose(&harness, &mut router, 1);
    let requests = std::mem::take(&mut harness.lock().secret_requests);
    harness.lock().secrets_unanswered = vec![WORKER.into()];
    router.all_due_again();
    assert_eq!(secret_reads(&harness, &mut router), 1);
    // Back, it is shown again.
    harness.lock().secrets_unanswered.clear();
    harness.lock().secret_requests = requests;
    router.secrets.due = true;
    router.tick().unwrap();
    assert_eq!(told(&harness, text), (1, 1));
}

/// A card that can't be made holds back neither the ones asked after it nor a later
/// one, and comes once it can.
#[test]
fn a_secret_card_that_fails_holds_back_no_other() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    let request = |id: &str, title: &str| {
        let request = secrets::tests::request(id, "Release", "publish", title);
        let mut request = serde_json::to_value(request).unwrap();
        request["expires_ms"] = json!(4_000_000_000_000_u64);
        request
    };
    harness.lock().fail_render_of = Some("first item");
    harness.lock().secret_requests =
        vec![request("r1", "first item"), request("r2", "second item")];
    router.secrets.due = true;
    router.tick().unwrap();
    assert_eq!(told(&harness, "second item"), (1, 0));
    harness
        .lock()
        .secret_requests
        .push(request("r3", "third item"));
    router.secrets.due = true;
    router.tick().unwrap();
    assert_eq!(told(&harness, "third item"), (1, 0));
    assert_eq!(told(&harness, "first item").0, 0);
    harness.lock().fail_render_of = None;
    router.all_due_again();
    router.tick().unwrap();
    let texts = ["first item", "second item", "third item"];
    assert_eq!(texts.map(|text| told(&harness, text).0), [1; 3]);
}

/// In a chat service the card's message says that its computer is away, without
/// buttons, and is the card again once that is back.
#[test]
fn a_secret_card_of_an_unlinked_computer_says_so_and_comes_back() {
    const WORKER: &str = "00112233aabbccdd";
    for telegram in [true, false] {
        let ((_directory, harness, mut router), text) = asks("secret", telegram);
        let id = vendetta_protocol::worker_prompt(WORKER, "r-0011223344556677");
        open_secret(&harness, &mut router, &id);
        router.tick().unwrap();
        let old = (button(&harness, "Deny"), newest(&harness));
        let sent = told(&harness, text);
        let requests = std::mem::take(&mut harness.lock().secret_requests);
        {
            let mut h = harness.lock();
            h.secrets_unanswered = vec![WORKER.into()];
            h.secrets_unlinked = true;
            h.edits.clear();
        }
        router.secret_workers_changed();
        // The service refuses at first: tried again.
        harness.lock().fail_edit_only = true;
        router.tick().unwrap();
        harness.lock().fail_edit_only = false;
        router.secrets.retry_at = None;
        router.tick().unwrap();
        let (_, message, away) = harness.lock().edits.last().unwrap().clone();
        assert_eq!(message, old.1);
        assert!(away.to_string().contains("can't be reached now"), "{away}");
        assert!(away.get("reply_markup").is_none());
        press(&harness, &mut router, 1, &old.0, &old.1);
        assert_eq!(last_answer(&harness), OLDER);

        harness.lock().secrets_unanswered.clear();
        harness.lock().secret_requests = requests;
        router.secrets.due = true;
        router.tick().unwrap();
        let (_, message, back) = harness.lock().edits.last().unwrap().clone();
        assert_eq!(message, old.1);
        assert!(back.to_string().contains(text), "{back}");
        assert!(back.get("reply_markup").is_some());
        assert!(!back.to_string().contains(&old.0));
        assert_eq!(told(&harness, text), sent, "not sent a second time");
        assert!(decisions(&harness).is_empty());
    }
}

/// The edit that hides a card may have arrived though its answer was lost: the computer
/// back by the next look, or the plugin restarted, its card is written again.
#[test]
fn a_secret_card_that_may_be_hidden_is_written_again() {
    const WORKER: &str = "00112233aabbccdd";
    for restarted in [false, true] {
        let ((directory, harness, mut router), text) = asks("secret", true);
        let id = vendetta_protocol::worker_prompt(WORKER, "r-0011223344556677");
        open_secret(&harness, &mut router, &id);
        router.tick().unwrap();
        let card = newest(&harness);
        let requests = std::mem::take(&mut harness.lock().secret_requests);
        {
            let mut h = harness.lock();
            h.secrets_unanswered = vec![WORKER.into()];
            h.secrets_unlinked = true;
            h.fail_edit_only = true;
        }
        router.secret_workers_changed();
        router.tick().unwrap();
        {
            let mut h = harness.lock();
            h.fail_edit_only = false;
            h.secrets_unanswered.clear();
            h.secret_requests = requests;
        }
        if restarted {
            drop(router);
            router = reopen(&directory, &harness);
            router.configure_secret_approvals(true);
        }
        router.secrets.retry_at = None;
        router.tick().unwrap();
        let (_, message, back) = harness.lock().edits.last().unwrap().clone();
        assert_eq!(message, card);
        assert!(back.to_string().contains(text), "{restarted}: {back}");
        // Known to have arrived, it is not written a third time.
        let edits = harness.lock().edits.len();
        router.secrets.due = true;
        router.tick().unwrap();
        assert_eq!(harness.lock().edits.len(), edits);
    }
}

/// Lost in one chat and confirmed in another, it waits in neither.
#[test]
fn a_secret_card_confirmed_in_another_chat_is_not_waited_for() {
    let ((_directory, harness, mut router), _) = asks("secret", true);
    lose(&harness, &mut router, 1);
    router.state.unseen[0].destination = destination(None);
    router.secrets.due = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    assert!(router.state.unseen.is_empty());
    router.all_due_again();
    assert_eq!(secret_reads(&harness, &mut router), 1);
}

/// A press proves that the card arrived: what follows it is new.
#[test]
fn what_follows_a_press_is_not_said_to_be_shown_again() {
    for label in ["1", "Other / custom"] {
        let ((_directory, harness, mut router), _) = asks("question", true);
        {
            let mut h = harness.lock();
            let page = |id: &str, text: &str| {
                json!({"id": id, "question": text,
                    "options": [{"label": "X"}, {"label": "Y"}], "custom": true})
            };
            let pages = [page("one", "First page"), page("two", "Second page")];
            let question = json!({"id": "f".repeat(32), "questions": pages});
            h.questions.insert("live-a".into(), question);
        }
        router.tick().unwrap();
        let card = (button(&harness, label), newest(&harness));
        unconfirm_question(&mut router);
        lose_next(&harness);
        router.tick().unwrap();
        assert_eq!(router.state.unseen.len(), 1);
        press(&harness, &mut router, 1, &card.0, &card.1);
        again(&mut router);
        assert!(router.state.unseen.is_empty(), "{label}");
        assert_eq!(told(&harness, "First page"), (1, 0), "{label}");
        let turned = usize::from(label == "1");
        assert_eq!(told(&harness, "Second page"), (turned, 0), "{label}");
    }
}

/// An agent that ended asks nothing more, on disk either.
#[test]
fn what_an_ended_agent_asked_is_forgotten() {
    for what in ["question", "dialog", "approval", "approval text"] {
        let ((_directory, harness, mut router), _) = asks(what, true);
        lose(&harness, &mut router, 1);
        assert_eq!(router.state.unseen.len(), 1, "{what}");
        harness.lock().agents.clear();
        router.tick().unwrap();
        assert!(router.state.topics[0].closed, "{what}");
        assert!(router.state.unseen.is_empty(), "{what}");
    }
}

#[test]
fn a_dialog_gone_while_the_agent_still_waits_is_forgotten() {
    let ((_directory, harness, mut router), text) = asks("dialog", true);
    lose(&harness, &mut router, 1);
    harness.lock().dialog = None;
    again(&mut router);
    assert!(router.state.unseen.is_empty());
    assert_eq!(told(&harness, text), (0, 0));
}
