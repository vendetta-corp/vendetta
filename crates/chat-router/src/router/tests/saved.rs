//! Messages that the agent's worker saves before it gives them.

use super::{
    albums::{photo_album_member, quiet_album},
    question_menus::sent_prompts,
    *,
};

/// Its worker saves messages, and answers one with `receipt`.
fn saving(state: &str, receipt: Option<Value>) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture(state, true);
    {
        let mut h = harness.lock();
        h.holds_behind_questions = true;
        h.agents[0]["saves_messages"] = json!(true);
        h.input_receipt = receipt;
    }
    router.tick().unwrap();
    (directory, harness, router)
}

fn waits(why: Option<&str>) -> Option<Value> {
    Some(
        json!({"id":"live-a","submitted":true,"prompt":"request-1","delivery":"waiting","reason":why}),
    )
}

fn say(harness: &Arc<Mutex<Harness>>, router: &Router, sequence: i64, text: &str) {
    let chat = router.state.topics[0].destination.clone().unwrap();
    write(harness, &chat, sequence, text);
}

fn write(harness: &Arc<Mutex<Harness>>, chat: &Destination, sequence: i64, text: &str) {
    let mut incoming = rich_update(sequence, chat.clone());
    incoming.message_id = Some(sequence.to_string());
    incoming.text = Some(text.into());
    incoming.request = Some(format!("request-{sequence}"));
    harness.lock().rich_updates.push(incoming);
}

/// Ticks until `done`, as a saved message is sent beside the router.
fn until(router: &mut Router, harness: &Arc<Mutex<Harness>>, done: impl Fn(&Harness) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        router.tick().unwrap();
        if done(&harness.lock()) {
            return;
        }
        assert!(Instant::now() < end, "{:?}", sent_text(harness));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whatever the agent does, its message goes to the worker at once, which says
/// what it waits for; it shows that, and no longer once the worker says so.
#[test]
fn a_saved_message_goes_past_every_state_and_shows_what_it_waits_for() {
    for (state, why, shown) in [
        ("approval", "approval", "asks for approval"),
        ("unknown", "unknown_state", "can't take it this moment"),
        ("running", "busy", ""),
    ] {
        let (_directory, harness, mut router) = saving(state, waits(Some(why)));
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| !h.waits.is_empty());
        assert_eq!(harness.lock().sent_as, ["request-1"], "{state}");
        assert!(router.held_prompts.is_empty(), "{state}");
        let (message, said) = harness.lock().waits.last().cloned().unwrap();
        assert_eq!(message, "1");
        assert!(
            said.starts_with("Waiting: ") && said.ends_with(shown),
            "{said}"
        );
        harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"read"})];
        router.receipts.due = true;
        until(&mut router, &harness, |h| {
            h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Read)))
        });
        assert_eq!(sent_prompts(&harness).len(), 1, "{state}");
    }
}

/// A try nobody answered is made again under the same request.
#[test]
fn an_unanswered_try_is_made_again_under_the_same_request() {
    let (_directory, harness, mut router) = saving("running", waits(None));
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| {
        h.calls.iter().any(|(name, _)| name == "send_message")
    });
    harness.lock().fail_input = false;
    until(&mut router, &harness, |h| {
        h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Waiting)))
    });
    let requests = harness.lock().sent_as.clone();
    assert!(requests.len() >= 2, "{requests:?}");
    assert!(requests.iter().all(|request| request == "request-1"));
}

/// `/stop` takes back what the worker still keeps, and counts it.
#[test]
fn a_stop_takes_back_what_the_worker_saved() {
    let (_directory, harness, mut router) = saving("running", waits(Some("native_inspection")));
    harness.lock().prompts =
        vec![json!({"prompt":"request-1","delivery":"waiting","why":"native_inspection"})];
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    say(&harness, &router, 2, "/stop");
    until(&mut router, &harness, |h| {
        h.calls.iter().any(|(name, _)| name == "cancel_prompt")
    });
    until(&mut router, &harness, |h| {
        h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Cancelled)))
    });
    assert_eq!(router.saved_waiting("conversation-a"), 0);
    let dropped = "The message that waited for the agent was dropped.";
    assert!(
        sent_text(&harness)
            .iter()
            .any(|said| said.contains(dropped))
    );
}

/// Where the worker saves nothing, or the message has no request, it is held
/// here as ever.
#[test]
fn a_message_its_worker_does_not_save_is_held_here() {
    for saves in [true, false] {
        let (_directory, harness, mut router) = saving("approval", None);
        harness.lock().agents[0]["saves_messages"] = json!(saves);
        router.tick().unwrap();
        say(&harness, &router, 1, "sentinel");
        if saves {
            harness.lock().rich_updates[0].request = None;
        }
        router.tick().unwrap();
        assert_eq!(router.held_prompts["conversation-a"].len(), 1, "{saves}");
        assert!(sent_prompts(&harness).is_empty(), "{saves}");
    }
}

/// Another platform's message has a name from the router: the worker saves it
/// too, and its chat, which marks no message, is told once that it waits.
#[test]
fn another_platforms_message_waits_in_the_worker_and_its_chat_is_told_once() {
    let (_directory, harness, mut router) = saving("running", waits(Some("busy")));
    harness.lock().holds_behind_questions = false;
    harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting","why":"busy"})];
    router.passing_wait = Duration::ZERO;
    say(&harness, &router, 1, "sentinel");
    harness.lock().rich_updates[0].request = None;
    for _ in 0..4 {
        router.receipts.due = true;
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().sent_as.len(), 1);
    assert!(router.held_prompts.is_empty());
    let sent = sent_text(&harness);
    let told = sent.iter().filter(|said| said.contains("goes once it can"));
    assert_eq!(told.count(), 1, "{sent:?}");
}

/// A router that stops while a message and one behind it are on their way: the
/// next asks their worker, follows the one it has, and has the other's device
/// send it again. Nothing is sent, refused or explained here.
#[test]
fn a_restart_while_messages_are_on_their_way_loses_none() {
    let (directory, harness, mut router) = saving("running", waits(None));
    router.send_timeout = Duration::from_millis(50);
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    say(&harness, &router, 2, "second");
    until(&mut router, &harness, |h| !h.sent_as.is_empty());
    assert!(router.state.topics[0].pending.is_some());
    let told = sent_text(&harness).len();
    // Its last try ends with it.
    if let Some(last) = router.sending[0].receiver.take() {
        let _ = last.recv();
    }
    drop(router);
    {
        let mut h = harness.lock();
        h.fail_input = false;
        h.sent_as.clear();
        h.rich_updates.clear();
        h.prompts = vec![json!({"prompt":"request-1","delivery":"waiting","why":"busy"})];
    }
    let mut router = reopen(&directory, &harness);
    until(&mut router, &harness, |h| !h.lost.is_empty());
    assert_eq!(harness.lock().lost, ["request-2"]);
    assert!(router.state.topics[0].pending.is_none());
    router.receipts.due = true;
    router.tick().unwrap();
    let waits = |h: &Harness| h.waits.last().is_some_and(|(message, _)| message == "1");
    assert!(
        waits(&harness.lock()),
        "{:?} {:?}",
        harness.lock().waits,
        harness.lock().input_deliveries
    );
    assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
    assert!(harness.lock().sent_as.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().lost.len(), 1, "asked for once");
}

/// A send nobody answered in time is asked for, and taken as its worker has it.
#[test]
fn a_send_that_timed_out_stands_as_its_worker_says() {
    for has in [true, false] {
        let (_directory, harness, mut router) = saving("running", None);
        router.send_timeout = Duration::from_millis(50);
        harness.lock().fail_input = true;
        if has {
            harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting"})];
        }
        say(&harness, &router, 1, "sentinel");
        let outcome = |h: &Harness| h.acknowledgments.last().map(|(_, _, outcome)| *outcome);
        until(&mut router, &harness, |h| outcome(h).is_some());
        let expected = if has {
            InputOutcome::Accepted
        } else {
            InputOutcome::Rejected
        };
        assert_eq!(outcome(&harness.lock()), Some(expected));
        let unsure = sent_text(&harness)
            .iter()
            .any(|said| said.contains("couldn't confirm"));
        assert_eq!(unsure, !has);
    }
}

/// Photos `sequences` as the app queues them, the first with the message's request.
fn show(harness: &Arc<Mutex<Harness>>, router: &Router, sequences: std::ops::RangeInclusive<i64>) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut h = harness.lock();
    let first = *sequences.start();
    let alone = first == *sequences.end();
    for sequence in sequences {
        let mut bytes = image_bytes();
        bytes.push(sequence as u8);
        h.photos.insert(format!("image-{sequence}"), bytes);
        let mut member = photo_album_member(sequence, destination.clone());
        member.message_id = Some(sequence.to_string());
        member.request = (sequence == first).then(|| format!("request-{sequence}"));
        if alone {
            member.media_group_id = None;
        }
        h.rich_updates.push(member);
    }
}

fn went(harness: &Harness) -> Vec<Value> {
    let sent = harness.calls.iter();
    sent.filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args.clone())
        .collect()
}

/// A photo or an album is one message that names its files, whatever its agent does. On another
/// computer they are written there first.
#[test]
fn photos_go_to_the_worker_as_one_message_with_their_files() {
    for (away, last) in [(false, 1), (false, 3), (true, 1)] {
        let (_directory, harness, mut router) = saving("approval", waits(Some("approval")));
        harness.lock().away_from_worker = away;
        show(&harness, &router, 1..=last);
        router.tick().unwrap();
        quiet_album(&mut router);
        until(&mut router, &harness, |h| !h.sent_as.is_empty());
        let h = harness.lock();
        assert_eq!(h.sent_as, ["request-1"]);
        let [sent] = &went(&h)[..] else {
            panic!("{:?}", h.calls)
        };
        let files = sent["files"].as_array().unwrap();
        assert_eq!(files.len(), last as usize);
        for file in files {
            let path = file.as_str().unwrap();
            assert!(sent["text"].as_str().unwrap().contains(path));
            assert!(away || Path::new(path).is_file());
        }
        assert!(router.held_prompts.is_empty());
    }
}

/// A router that stops while only it has a message (an album being collected, one behind that, one
/// held for its agent): the device sends each again, and the chat is told of no loss.
#[test]
fn a_restart_while_an_album_is_collected_has_it_sent_again_whole() {
    for held in [false, true] {
        let (directory, harness, mut router) = saving("approval", waits(None));
        if held {
            harness.lock().agents[0]["saves_messages"] = json!(false);
            show(&harness, &router, 1..=1);
        } else {
            show(&harness, &router, 1..=2);
        }
        say(&harness, &router, 3, "behind");
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert_eq!(router.held_prompts.is_empty(), !held);
        assert!(harness.lock().sent_as.is_empty());
        let told = sent_text(&harness).len();
        drop(router);
        harness.lock().rich_updates.clear();
        let mut router = reopen(&directory, &harness);
        until(&mut router, &harness, |h| h.lost.len() == 2);
        router.tick().unwrap();
        assert_eq!(harness.lock().lost, ["request-1", "request-3"]);
        assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
        assert!(harness.lock().sent_as.is_empty());
    }
}

/// An agent's computer behind a real connection.
#[derive(Default)]
struct Computer {
    away: bool,
    /// It takes a message, and goes away before it says so.
    saves: bool,
    /// The requests sent to it.
    sent: Vec<Value>,
    /// What it saved.
    has: Vec<Value>,
    /// How often it was asked in vain what it has.
    asked: usize,
    /// Its disk is full: it takes no message, and can't tell what it has.
    full: bool,
    /// What was taken back; and why nothing can be, where it is so.
    cancelled: Vec<Value>,
    keeps: Option<&'static str>,
    /// Its worker is of an earlier release: it knows of no message it can't cancel.
    older: bool,
    /// It can't say whether it took a message back.
    unsure: bool,
    /// Cancelled before they came.
    never: Vec<Value>,
    /// It refuses the next send that reaches it; and how many it refused so.
    refuses: bool,
    refused: usize,
}

impl Computer {
    /// A send it was still handling gets to its inbox.
    fn lands(&mut self, request: Value) {
        if !self.has.contains(&request) && !self.never.contains(&request) {
            self.has.push(request);
        }
    }
}

type There = Arc<std::sync::Mutex<Computer>>;

fn answers(there: &There, number: usize, method: &str, params: &Value) -> Result<Value, String> {
    let gone = || Err("worker_unreachable: desk is not linked to the coordinator now".to_owned());
    let mut computer = there.lock().unwrap();
    match method {
        "hello" => {
            Ok(json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "/tmp/tmux.sock"}))
        }
        "harnesses" => Ok(super::agy_sending::harnesses_reply()),
        // Its agents are not in it, and nothing says so.
        "list_agents" if computer.away => Ok(json!({"agents": []})),
        "list_agents" => {
            let id = format!("claude-{number}");
            let mut agent = super::agy_sending::claude_agent(&id, "conv-claude", "proc-claude");
            agent["saves_messages"] = json!(true);
            Ok(json!({"agents": [agent]}))
        }
        "send_message" => {
            let request = params["request"].clone();
            computer.sent.push(request.clone());
            if computer.full {
                return Err("the disk is full".into());
            }
            if computer.refuses && !computer.away {
                computer.refuses = false;
                computer.refused += 1;
                return Ok(
                    json!({"id": params["id"], "submitted": false, "rejected": true, "reason": "busy"}),
                );
            }
            if computer.away || computer.saves {
                if computer.away {
                    return gone();
                }
                computer.has.push(request);
                computer.away = true;
                return Err("Its link ended before it answered".into());
            }
            computer.lands(request.clone());
            Ok(
                json!({"id": params["id"], "submitted": true, "prompt": request,
                "delivery": "waiting", "reason": "busy"}),
            )
        }
        "prompts" if computer.away => {
            computer.asked += usize::from(params["prompts"].is_array());
            gone()
        }
        "prompts" if computer.full => {
            computer.asked += 1;
            Ok(json!({"prompts": [], "unanswered": params["prompts"], "disk_full": true}))
        }
        "cancel_prompt" if computer.away => gone(),
        "cancel_prompt" if computer.unsure => {
            Err("Whether the message was withdrawn is unknown".into())
        }
        "cancel_prompt" => {
            let prompt = params["prompt"].clone();
            let why = match computer.has.contains(&prompt) {
                false if computer.older => Some("unknown"),
                false => {
                    computer.never.push(prompt.clone());
                    Some("never")
                }
                true => computer.keeps,
            };
            if why.is_none() {
                computer.has.retain(|has| *has != prompt);
                computer.cancelled.push(prompt.clone());
            }
            Ok(json!({"prompt": prompt, "cancelled": why.is_none(), "reason": why}))
        }
        "prompts" => {
            let has = computer.has.iter();
            let has = has.map(|request| {
                json!({"prompt": request, "conversation_key": "conv-claude",
                    "delivery": "waiting", "why": "busy"})
            });
            Ok(json!({"prompts": has.collect::<Vec<_>>()}))
        }
        "process_gone" => Ok(json!({"gone": false, "project_removed": false})),
        "list_history" => Ok(json!({"entries": []})),
        "list_workers" => Err("Unknown method list_workers: this is a worker".into()),
        _ => Ok(super::agy_sending::nothing_new(method, params)),
    }
}

fn desk() -> (TempDir, There, Arc<Mutex<Harness>>) {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_OWED_AGAIN_MS", "50") };
    let directory = TempDir::new().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let there = There::default();
    let computer = there.clone();
    crate::line::tests::serve(
        &directory.path().join("control.sock"),
        Arc::new(move |number, method: &str, params: &Value| {
            answers(&computer, number, method, params)
        }),
    );
    let harness = Arc::new(Mutex::new(Harness::default()));
    harness.lock().telegram = true;
    harness.lock().holds_behind_questions = true;
    (directory, there, harness)
}

fn at_desk(directory: &TempDir, harness: &Arc<Mutex<Harness>>) -> Router {
    let socket = directory.path().join("control.sock");
    let client = vendetta_protocol_rt::Client::connect(&socket, "test").unwrap();
    let mut router = Router::open(
        directory.path().join("state.json"),
        Backend::client(Arc::new(client)),
        Box::new(FakeTransport(harness.clone())),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .unwrap();
    let harnesses = super::agy_sending::harnesses_reply();
    router.configure_harnesses(serde_json::from_value(harnesses["harnesses"].clone()).unwrap());
    router.send_inline_wait = Duration::ZERO;
    router.send_timeout = Duration::from_millis(200);
    router.tick().unwrap();
    router
}

const AWAY: &str = "Waiting: the agent's computer doesn't answer";

/// A computer saves a message and goes away, its answer lost: the message is asked for under its
/// request for as long as it takes. It and the one behind it show what they wait for, and nothing
/// gives them up or says that they were not submitted.
#[test]
fn a_message_to_a_computer_that_went_away_waits_and_is_never_given_up() {
    let (directory, there, harness) = desk();
    let mut router = at_desk(&directory, &harness);
    there.lock().unwrap().saves = true;
    say(&harness, &router, 1, "sentinel");
    say(&harness, &router, 2, "behind it");
    // Three rounds, each of which found nobody.
    until(&mut router, &harness, |h| {
        there.lock().unwrap().asked >= 3 && h.waits.len() == 2
    });
    let waits = harness.lock().waits.clone();
    assert_eq!(
        waits,
        [("1".into(), AWAY.into()), ("2".into(), AWAY.into())]
    );
    super::expiry::backdate_fences(&mut router);
    let asked = there.lock().unwrap().asked;
    until(&mut router, &harness, |_| {
        there.lock().unwrap().asked > asked
    });
    let said = sent_text(&harness);
    let untrue = |said: &String| said.contains("submitted") || said.contains("cleared");
    assert!(!said.iter().any(untrue), "{said:?}");
    assert!(harness.lock().acknowledgments.is_empty(), "{said:?}");
    {
        let mut computer = there.lock().unwrap();
        (computer.away, computer.saves) = (false, false);
    }
    until(&mut router, &harness, |h| h.acknowledgments.len() == 2);
    let outcomes = harness.lock().acknowledgments.clone();
    assert!(
        outcomes
            .iter()
            .all(|(_, _, outcome)| *outcome == InputOutcome::Accepted)
    );
    assert_eq!(there.lock().unwrap().has, ["request-1", "request-2"]);
    let said = sent_text(&harness);
    assert!(!said.iter().any(untrue), "{said:?}");
}

/// The router starts anew while that computer is away: the message shows that it waits, and once
/// the computer answers it is followed there, or sent again where it never came.
#[test]
fn a_restart_while_the_computer_is_away_shows_what_waits() {
    for saved in [true, false] {
        let (directory, there, harness) = desk();
        let mut router = at_desk(&directory, &harness);
        there.lock().unwrap().saves = true;
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |_| there.lock().unwrap().asked > 0);
        drop(router);
        {
            let mut h = harness.lock();
            h.rich_updates.clear();
            h.input_deliveries.clear();
            h.waits.clear();
        }
        if !saved {
            there.lock().unwrap().has.clear();
        }
        let mut router = at_desk(&directory, &harness);
        until(&mut router, &harness, |h| !h.waits.is_empty());
        assert_eq!(harness.lock().waits, [("1".into(), AWAY.into())]);
        assert!(harness.lock().lost.is_empty());
        {
            let mut computer = there.lock().unwrap();
            (computer.away, computer.saves) = (false, false);
        }
        if saved {
            until(&mut router, &harness, |h| h.waits.len() == 2);
            assert!(harness.lock().lost.is_empty());
        } else {
            until(&mut router, &harness, |h| !h.lost.is_empty());
            let last = harness.lock().input_deliveries.last().cloned();
            assert_eq!(last, Some(("1".into(), None)), "its wait is over");
        }
    }
}

/// Once its computer is removed, the message ends: nothing will answer for it.
#[test]
fn a_message_to_a_computer_that_was_removed_ends() {
    let (directory, there, harness) = desk();
    let mut router = at_desk(&directory, &harness);
    there.lock().unwrap().saves = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    let end = Instant::now() + Duration::from_secs(20);
    while harness.lock().acknowledgments.is_empty() {
        assert!(Instant::now() < end);
        // As its history says of a computer that was removed.
        router.chats.deleted.insert("conv-claude".into());
        router.poll_sending().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(router.sending.is_empty());
    let last = harness.lock().input_deliveries.last().cloned();
    assert_eq!(last, Some(("1".into(), None)));
}

/// Removed after a restart, that computer may still have run it: the message is told as
/// unconfirmed, and no device sends it again.
#[test]
fn a_message_left_by_a_restart_on_a_removed_computer_is_unconfirmed() {
    let (directory, there, harness) = desk();
    let mut router = at_desk(&directory, &harness);
    there.lock().unwrap().saves = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |_| there.lock().unwrap().asked > 0);
    drop(router);
    harness.lock().rich_updates.clear();
    let mut router = at_desk(&directory, &harness);
    assert_eq!(router.state.owed.len(), 1);
    // As its history says of a computer that was removed.
    router.chats.deleted.insert("conv-claude".into());
    router.settle_owed().unwrap();
    assert!(router.state.owed.is_empty());
    let h = harness.lock();
    assert!(h.lost.is_empty());
    assert_eq!(h.acknowledgments.last().unwrap().2, InputOutcome::Rejected);
    drop(h);
    let said = sent_text(&harness);
    assert!(
        said.iter().any(|said| said.contains("couldn't confirm")),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|said| said.contains("submitted")),
        "{said:?}"
    );
}

/// Cancel pressed on the owner's message `message`.
pub(super) fn press_cancel(
    harness: &Arc<Mutex<Harness>>,
    router: &Router,
    sequence: i64,
    message: &str,
) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut press = rich_update(sequence, destination);
    (press.message_id, press.text) = (None, None);
    press.callback = Some(crate::Callback {
        id: format!("cancel-{sequence}"),
        message_id: message.into(),
        data: crate::CANCEL_WAITING.into(),
    });
    harness.lock().rich_updates.push(press);
}

fn is_back(there: &There) {
    let mut computer = there.lock().unwrap();
    (computer.away, computer.saves) = (false, false);
}

const CANCELS: &str = "Being cancelled, once the agent's computer answers";

fn ends_cancelled(harness: &Harness) -> bool {
    harness.input_deliveries.last()
        == Some(&("1".into(), Some(crate::app_wire::Receipt::Cancelled)))
}

/// Cancelled while its computer is away, a message is taken back there once that answers, saved or
/// not, also by a router that started since; it is never sent again, nor by its device.
#[test]
fn a_message_cancelled_while_its_computer_is_away_never_goes() {
    for (saved, restart) in [(true, false), (false, false), (true, true), (false, true)] {
        let (directory, there, harness) = desk();
        let mut router = at_desk(&directory, &harness);
        there.lock().unwrap().saves = true;
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| !h.waits.is_empty());
        if !saved {
            there.lock().unwrap().has.clear();
        }
        press_cancel(&harness, &router, 2, "1");
        let cancels = |h: &Harness| h.waits.last() == Some(&("1".into(), CANCELS.into()));
        until(&mut router, &harness, cancels);
        if restart {
            drop(router);
            harness.lock().rich_updates.clear();
            router = at_desk(&directory, &harness);
            let asked = there.lock().unwrap().asked;
            until(&mut router, &harness, |_| {
                there.lock().unwrap().asked > asked
            });
        }
        assert!(!ends_cancelled(&harness.lock()), "nobody knows yet");
        let sent = there.lock().unwrap().sent.len();
        is_back(&there);
        until(&mut router, &harness, ends_cancelled);
        let mut computer = there.lock().unwrap();
        assert_eq!(computer.cancelled.len(), usize::from(saved));
        if !saved {
            computer.lands(json!("request-1"));
        }
        assert!(computer.has.is_empty());
        assert_eq!(computer.sent.len(), sent, "{saved} {restart}");
        assert!(harness.lock().lost.is_empty(), "{saved} {restart}");
        assert!(router.sending.is_empty() && router.state.owed.is_empty());
    }
}

/// A worker of an earlier release says of one that may have arrived, or is still being taken, what
/// it says of one it never had: it is not told as cancelled, nor sent again. The same where a worker
/// answers, and can't say.
#[test]
fn a_message_an_older_worker_does_not_know_is_not_told_as_cancelled() {
    for (older, restart) in [(true, false), (true, true), (false, false), (false, true)] {
        let (directory, there, harness) = desk();
        let mut router = at_desk(&directory, &harness);
        there.lock().unwrap().saves = true;
        there.lock().unwrap().older = older;
        there.lock().unwrap().unsure = !older;
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| !h.waits.is_empty());
        there.lock().unwrap().has.clear();
        press_cancel(&harness, &router, 2, "1");
        let cancels = |h: &Harness| h.waits.last() == Some(&("1".into(), CANCELS.into()));
        until(&mut router, &harness, cancels);
        if restart {
            drop(router);
            harness.lock().rich_updates.clear();
            router = at_desk(&directory, &harness);
        }
        let sent = there.lock().unwrap().sent.len();
        is_back(&there);
        let end = Instant::now() + Duration::from_secs(20);
        while !(router.sending.is_empty() && router.state.owed.is_empty()) {
            assert!(Instant::now() < end, "{older} {restart}");
            router.tick().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        let told = sent_text(&harness);
        assert!(
            told.iter().any(|text| text.contains("couldn't confirm")),
            "{older} {restart}: {told:?}"
        );
        assert!(!ends_cancelled(&harness.lock()), "{older} {restart}");
        assert!(harness.lock().lost.is_empty(), "{older} {restart}");
        assert_eq!(there.lock().unwrap().sent.len(), sent, "{older} {restart}");
    }
}

/// One the agent had already is never told as cancelled.
#[test]
fn a_message_that_ran_before_its_cancel_came_is_told_so() {
    for (why, said) in [
        ("read", "It already went to the agent."),
        ("uncertain", "It may already have reached the agent."),
    ] {
        for restart in [false, true] {
            let (directory, there, harness) = desk();
            let mut router = at_desk(&directory, &harness);
            there.lock().unwrap().saves = true;
            there.lock().unwrap().keeps = Some(why);
            say(&harness, &router, 1, "sentinel");
            until(&mut router, &harness, |h| !h.waits.is_empty());
            press_cancel(&harness, &router, 2, "1");
            let cancels = |h: &Harness| h.waits.last() == Some(&("1".into(), CANCELS.into()));
            until(&mut router, &harness, cancels);
            if restart {
                drop(router);
                harness.lock().rich_updates.clear();
                router = at_desk(&directory, &harness);
            }
            is_back(&there);
            let end = Instant::now() + Duration::from_secs(20);
            while !sent_text(&harness).iter().any(|text| text.contains(said)) {
                assert!(
                    Instant::now() < end,
                    "{why} {restart}: {:?}",
                    sent_text(&harness)
                );
                router.tick().unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            let h = harness.lock();
            assert!(!ends_cancelled(&h), "{why} {restart}");
            assert!(h.lost.is_empty(), "{why} {restart}");
            assert_eq!(there.lock().unwrap().has, ["request-1"]);
        }
    }
}

/// A full disk is told as such, and once there is room the message goes.
#[test]
fn a_full_disk_there_is_the_reason_a_message_waits() {
    const FULL: &str = "Waiting: the disk of the agent's computer is full";
    for marks in [true, false] {
        let (directory, there, harness) = desk();
        harness.lock().holds_behind_questions = marks;
        let mut router = at_desk(&directory, &harness);
        there.lock().unwrap().full = true;
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |_| there.lock().unwrap().asked >= 3);
        router.tick().unwrap();
        let told = |text: &str| {
            let sent = sent_text(&harness);
            sent.iter().filter(|said| said.contains(text)).count()
        };
        if marks {
            assert_eq!(harness.lock().waits, [("1".into(), FULL.into())]);
        } else {
            assert_eq!(told(FULL), 1, "{:?}", sent_text(&harness));
        }
        assert_eq!(told("couldn't confirm") + told("doesn't answer"), 0);
        there.lock().unwrap().full = false;
        until(&mut router, &harness, |h| !h.acknowledgments.is_empty());
        assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Accepted);
        assert_eq!(there.lock().unwrap().has, ["request-1"]);
    }
}

/// A chat that marks no message says once that they wait for a computer, and once more when it goes
/// away again.
#[test]
fn a_chat_without_marks_is_told_once_that_its_computer_is_away() {
    let (directory, there, harness) = desk();
    harness.lock().holds_behind_questions = false;
    let mut router = at_desk(&directory, &harness);
    let told = || {
        let sent = sent_text(&harness);
        sent.iter().filter(|said| said.contains(AWAY)).count()
    };
    for round in 1..=2 {
        there.lock().unwrap().saves = true;
        let asked = there.lock().unwrap().asked;
        let first = round as i64 * 10;
        say(&harness, &router, first, "sentinel");
        say(&harness, &router, first + 1, "behind it");
        until(&mut router, &harness, |_| {
            there.lock().unwrap().asked >= asked + 3
        });
        router.tick().unwrap();
        assert_eq!(told(), round, "{:?}", sent_text(&harness));
        is_back(&there);
        until(&mut router, &harness, |h| {
            h.acknowledgments.len() == round * 2
        });
    }
    assert_eq!(there.lock().unwrap().has.len(), 4);
}

/// After a restart a computer that answers slowly holds up nothing of another's.
#[test]
fn a_slow_computer_holds_up_no_other_after_a_restart() {
    const FAR: &str = "0123456789abcdef";
    let (directory, harness, mut router) = saving("running", waits(None));
    router.send_timeout = Duration::from_millis(50);
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.sent_as.is_empty());
    let mut owed = serde_json::to_value(&router.state.owed[0]).unwrap();
    drop(router);
    harness.lock().fail_input = false;
    harness.lock().rich_updates.clear();
    let mut router = reopen(&directory, &harness);
    // One more, for a conversation of another computer.
    let mut far: Topic = serde_json::from_value(json!(router.state.topics[0])).unwrap();
    let theirs = vendetta_protocol::conversation_key("", "claude", 1, "", "theirs");
    far.conversation_key = vendetta_protocol::worker_key(FAR, &theirs).unwrap();
    let chat = far.destination.as_mut().unwrap();
    chat.thread = Some("987".into());
    let chat = json!(chat);
    router.state.topics.push(far);
    (owed["request"], owed["sequence"]) = (json!("request-9"), json!(9));
    (owed["message"], owed["destination"]) = (json!("9"), chat);
    router
        .state
        .owed
        .push(serde_json::from_value(owed).unwrap());
    let before = router.state.owed.len();
    router.state.reclaim();
    let (slow, answers) = std::sync::mpsc::channel();
    router.owed_answers.insert(FAR.into(), answers);
    until(&mut router, &harness, |h| h.lost == ["request-1"]);
    assert_eq!(router.state.owed.len(), before - 1);
    drop(slow);
}

/// The refusal of a cancelled message's last try says nothing of an earlier one, whose answer was
/// lost: its worker is asked, and one that ran is not told as cancelled.
#[test]
fn a_message_cancelled_as_its_last_try_was_refused_is_told_as_its_worker_says() {
    for ran in [true, false] {
        let (directory, there, harness) = desk();
        let mut router = at_desk(&directory, &harness);
        router.send_timeout = Duration::from_secs(1);
        there.lock().unwrap().saves = true;
        there.lock().unwrap().keeps = ran.then_some("read");
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| !h.waits.is_empty());
        if !ran {
            there.lock().unwrap().has.clear();
        }
        press_cancel(&harness, &router, 2, "1");
        let cancels = |h: &Harness| h.waits.last() == Some(&("1".into(), CANCELS.into()));
        until(&mut router, &harness, cancels);
        there.lock().unwrap().refuses = true;
        is_back(&there);
        let end = Instant::now() + Duration::from_secs(20);
        while !(router.sending.is_empty() && router.state.owed.is_empty()) {
            assert!(Instant::now() < end, "{ran}");
            router.tick().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(there.lock().unwrap().refused, 1, "{ran}");
        assert_eq!(ends_cancelled(&harness.lock()), !ran, "{ran}");
        let told = sent_text(&harness);
        let went = told.iter().any(|text| text.contains("It already went"));
        assert_eq!(went, ran, "{told:?}");
    }
}

/// Nor is one held for an approval sent again by its device, once it was cancelled or dropped by a
/// /stop: the router died before anything else was saved.
#[test]
fn a_held_message_that_was_cancelled_or_stopped_is_not_asked_for_again() {
    for stop in [false, true] {
        let (directory, harness, mut router) = saving("approval", waits(None));
        harness.lock().agents[0]["saves_messages"] = json!(false);
        say(&harness, &router, 1, "held words");
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert!(!router.held_prompts.is_empty());
        if stop {
            say(&harness, &router, 2, "/stop");
        } else {
            press_cancel(&harness, &router, 2, "1");
        }
        router.tick().unwrap();
        assert!(router.held_prompts.is_empty(), "{stop}");
        drop(router);
        harness.lock().rich_updates.clear();
        assert_not_asked_again(reopen(&directory, &harness), &harness, "request-1");
    }
}

/// The same of one behind a message that is still on its way.
#[test]
fn a_message_cancelled_behind_another_is_not_asked_for_again() {
    let (directory, there, harness) = desk();
    let mut router = at_desk(&directory, &harness);
    there.lock().unwrap().saves = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    say(&harness, &router, 2, "behind");
    let end = Instant::now() + Duration::from_secs(20);
    while router.sending.iter().all(|send| send.held.is_empty()) {
        assert!(Instant::now() < end);
        router.tick().unwrap();
    }
    press_cancel(&harness, &router, 3, "2");
    router.tick().unwrap();
    assert!(router.sending.iter().all(|send| send.held.is_empty()));
    drop(router);
    harness.lock().rich_updates.clear();
    let router = at_desk(&directory, &harness);
    is_back(&there);
    assert_not_asked_again(router, &harness, "request-2");
}

/// Everything the router before `router` left is settled, and `request` was not told as lost.
fn assert_not_asked_again(mut router: Router, harness: &Arc<Mutex<Harness>>, request: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        router.tick().unwrap();
        if router.state.owed.is_empty() {
            break;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    let lost = format!("{:?}", harness.lock().lost);
    assert!(!lost.contains(request), "{lost}");
}

/// The agent of the chat exited, and `closed` says whether someone closed it.
fn ended(harness: &Arc<Mutex<Harness>>, closed: bool) {
    prepare_dead_resume(harness);
    let mut h = harness.lock();
    h.history[0]["saves_messages"] = json!(true);
    h.history[0]["closed"] = json!(closed);
    let agent = &mut h.resumed_agents.as_mut().unwrap()[0];
    (agent["state"], agent["saves_messages"]) = (json!("idle"), json!(true));
    if closed {
        h.ended.insert("process-a".into(), "stopped");
    }
    if let Some(receipt) = &mut h.input_receipt {
        receipt["id"] = json!("archive-a");
    }
}

/// Its worker started the agent again.
fn started(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    h.agents = h.resumed_agents.clone().unwrap();
}

/// The handles that messages went to.
fn sent_to(harness: &Harness) -> Vec<String> {
    let calls = harness.calls.iter();
    let sent = calls.filter(|(name, _)| name == "send_message");
    sent.map(|(_, args)| args["id"].as_str().unwrap().to_owned())
        .collect()
}

/// A message to a chat whose agent ended goes to its worker at once, which starts the agent for it:
/// nothing is resumed or held here, and the next one goes to the agent that runs then.
#[test]
fn a_message_to_an_ended_agent_goes_to_its_worker() {
    for closed in [false, true] {
        let (_directory, harness, mut router) = saving("idle", waits(None));
        ended(&harness, closed);
        for seen in [false, true] {
            if seen {
                router.tick().unwrap();
            }
        }
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| {
            h.input_deliveries.last()
                == Some(&("1".into(), Some(crate::app_wire::Receipt::Waiting)))
        });
        assert_eq!(sent_to(&harness.lock()), ["archive-a"], "{closed}");
        assert!(router.held_prompts.is_empty() && router.state.topics[0].pending.is_none());
        started(&harness);
        router.tick().unwrap();
        assert_eq!(router.state.topics[0].process_key, "process-resumed");
        assert!(!router.state.topics[0].closed);
        harness.lock().input_receipt = None;
        say(&harness, &router, 2, "next");
        until(&mut router, &harness, |h| h.sent_as.len() == 2);
        assert_eq!(sent_to(&harness.lock()), ["archive-a", "resumed"]);
        assert!(resume_calls(&harness).is_empty());
    }
}

/// The same while a /stop of the chat's, or a stop from elsewhere, still ends it. The chat's own stop
/// goes on to its end.
#[test]
fn a_message_sent_while_its_agent_stops_goes_to_its_worker() {
    for own in [true, false] {
        let (_directory, harness, mut router) = saving("running", waits(None));
        if own {
            harness.lock().close_stopping = true;
            say(&harness, &router, 1, "/stop");
        } else {
            harness.lock().agents[0]["stopping_ms"] = json!(vendetta_protocol::now_ms_i64());
        }
        router.tick().unwrap();
        say(&harness, &router, 2, "sentinel");
        until(&mut router, &harness, |h| h.sent_as == ["request-2"]);
        router.tick().unwrap();
        assert_eq!(sent_to(&harness.lock()), ["live-a"], "{own}");
        assert!(router.held_prompts.is_empty());
        let stops = matches!(
            router.state.topics[0].pending,
            Some(Pending::Terminate { .. })
        );
        assert_eq!(stops, own);
        ended(&harness, true);
        router.tick().unwrap();
        assert!(router.state.topics[0].pending.is_none());
        started(&harness);
        router.tick().unwrap();
        assert!(!router.state.topics[0].closed);
        assert_eq!(harness.lock().sent_as.len(), 1);
        assert!(resume_calls(&harness).is_empty());
    }
}

/// The stop that ended its agent before it came drops nothing of a message, also where its worker
/// answers only at a later try.
#[test]
fn an_earlier_stop_does_not_drop_a_message_on_its_way() {
    let (_directory, harness, mut router) = saving("idle", waits(None));
    ended(&harness, true);
    router.tick().unwrap();
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    say(&harness, &router, 2, "behind");
    until(&mut router, &harness, |h| h.sent_as.len() > 1);
    harness.lock().fail_input = false;
    until(&mut router, &harness, |h| {
        h.sent_as.last().is_some_and(|sent| sent == "request-2")
    });
    assert!(
        harness
            .lock()
            .sent_as
            .iter()
            .any(|sent| sent == "request-1")
    );
    assert!(
        !sent_text(&harness)
            .iter()
            .any(|said| said.contains("dropped"))
    );
}

/// A /stop takes back a message whose agent is yet to start.
#[test]
fn a_stop_takes_back_a_message_that_starts_its_agent() {
    let (_directory, harness, mut router) = saving("idle", waits(None));
    ended(&harness, true);
    router.tick().unwrap();
    harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting"})];
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| h.sent_as.len() == 1);
    say(&harness, &router, 2, "/stop");
    until(&mut router, &harness, |h| {
        h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Cancelled)))
    });
}

/// Words to an agent in a sandbox are saved by the host's worker as any other's; a photo goes as
/// bytes, which nothing keeps, so it waits here as ever.
#[test]
fn words_to_a_sandboxes_agent_are_saved_and_a_photo_is_not() {
    let (_directory, harness, mut router) = saving("approval", waits(Some("approval")));
    harness.lock().agents[0]["sandbox"] = json!({"name": "groceries", "state": "running", "pid": 5,
        "pane": "%3", "window": "@1", "session": "groceries"});
    router.tick().unwrap();
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    assert_eq!(harness.lock().sent_as, ["request-1"]);
    assert!(router.held_prompts.is_empty());
    let agent = super::super::targets::listed_agent(&harness.lock().agents[0]);
    let agent = agent.unwrap().unwrap();
    let mut photo = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    photo.request = Some("request-2".into());
    assert!(router.goes_saved(&photo, &agent));
    photo.photo = Some(vendetta_media::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    assert!(!router.goes_saved(&photo, &agent));
}

/// A command to an agent whose sandbox does not answer now is saved as words are: whether a question
/// is open there is asked before it is given.
#[test]
fn a_command_to_a_sandbox_that_does_not_answer_is_saved() {
    let (_directory, harness, mut router) = saving("idle", waits(Some("unavailable")));
    harness.lock().agents[0]["sandbox"] = json!({"name": "groceries", "state": "unreachable",
        "pid": 5, "pane": "%3", "window": "@1", "session": "groceries"});
    router.tick().unwrap();
    harness.lock().question_refused = Some("sandbox_unreachable: groceries's link is down");
    say(&harness, &router, 1, "/rename sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    assert_eq!(harness.lock().sent_as, ["request-1"]);
}

/// As [`saving`], on a platform that gives a message again itself.
fn giving_again() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = saving("running", None);
    harness.lock().gives_again = true;
    router.send_timeout = Duration::from_millis(50);
    (directory, harness, router)
}

/// The router ends while what it took is on its way and its worker has none of it.
fn cut_short(
    directory: &TempDir,
    harness: &Arc<Mutex<Harness>>,
    mut router: Router,
    messages: usize,
) -> Router {
    harness.lock().fail_input = true;
    let end = Instant::now() + Duration::from_secs(20);
    while router.sending.is_empty() || router.state.owed.len() < messages {
        router.tick().unwrap();
        assert!(Instant::now() < end);
    }
    if let Some(last) = router.sending[0].receiver.take() {
        let _ = last.recv();
    }
    drop(router);
    let mut h = harness.lock();
    h.fail_input = false;
    h.sent_as.clear();
    drop(h);
    reopen(directory, harness)
}

/// What the worker never got before a restart is taken anew from the platform, in order and
/// under the ids it had, and nobody is told anything.
#[test]
fn a_platform_that_gives_messages_again_loses_none_over_a_restart() {
    let (directory, harness, mut router) = giving_again();
    let told = sent_text(&harness).len();
    say(&harness, &router, 1, "sentinel");
    say(&harness, &router, 2, "second");
    router = cut_short(&directory, &harness, router, 2);
    // Sent since: it goes after them.
    say(&harness, &router, 3, "third");
    until(&mut router, &harness, |h| h.sent_as.len() == 3);
    let sent = harness.lock().sent_as.clone();
    assert_eq!(sent, ["request-1", "request-2", "request-3"]);
    until(&mut router, &harness, |h| h.kept.is_empty());
    assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
}

/// Until its worker has a message, the platform is to keep it.
#[test]
fn a_platform_keeps_a_message_until_its_worker_has_it() {
    let (_directory, harness, mut router) = giving_again();
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| h.kept == [1]);
    harness.lock().fail_input = false;
    until(&mut router, &harness, |h| h.kept.is_empty());
}

/// A message its platform has no more is told once, and holds up nothing.
#[test]
fn a_message_its_platform_lost_is_told() {
    let (directory, harness, router) = giving_again();
    say(&harness, &router, 1, "sentinel");
    let mut router = cut_short(&directory, &harness, router, 1);
    harness.lock().rich_updates.clear();
    say(&harness, &router, 2, "second");
    until(&mut router, &harness, |h| h.sent_as == ["request-2"]);
    let sent = sent_text(&harness);
    let told = sent.iter().filter(|said| said.contains("Send it again"));
    assert_eq!(told.count(), 1, "{sent:?}");
}

/// What the worker saved before the restart is followed, never sent again.
#[test]
fn a_message_its_worker_has_is_not_given_again() {
    let (directory, harness, router) = giving_again();
    say(&harness, &router, 1, "sentinel");
    let mut router = cut_short(&directory, &harness, router, 1);
    harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting","why":"busy"})];
    until(&mut router, &harness, |h| h.kept.is_empty());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(harness.lock().lost.is_empty());
    assert!(harness.lock().sent_as.is_empty());
}

/// A Stop drops what waits to be settled after a restart.
#[test]
fn a_stop_after_a_restart_drops_what_was_left() {
    let (directory, harness, router) = giving_again();
    say(&harness, &router, 1, "sentinel");
    let mut router = cut_short(&directory, &harness, router, 1);
    let key = router.state.topics[0].conversation_key.clone();
    router.drop_waiting(&key).unwrap();
    until(&mut router, &harness, |h| h.kept.is_empty());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(harness.lock().sent_as.is_empty());
    let sent = sent_text(&harness);
    assert!(
        sent.iter().any(|said| said.starts_with("Stopped")),
        "{sent:?}"
    );
}

/// A message written in the main chat goes to the Master, whose own chat is another: it is noted
/// and given again like any, though no other Master is started while that one is not listed yet.
#[test]
fn the_main_chat_loses_none_over_a_restart() {
    // SAFETY: this test's own process, before any other thread reads its environment.
    unsafe { std::env::set_var("VENDETTA_TEST_OWED_AGAIN_MS", "50") };
    let (directory, harness, mut router) = giving_again();
    configure_master(&harness, &mut router);
    router.configure_master_start(true);
    router.tick().unwrap();
    assert!(router.state.topics[0].destination != Some(destination(None)));
    let told = sent_text(&harness).len();
    let main = destination(None);
    write(&harness, &main, 1, "sentinel");
    write(&harness, &main, 2, "second");
    let mut router = cut_short(&directory, &harness, router, 2);
    router.has_master = true;
    router.configure_master_start(true);
    harness.lock().partial_listing = true;
    for _ in 0..5 {
        let _ = router.tick();
        // sleep-ok: a window in which nothing may be sent, nor another Master started.
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(router.state.owed.len(), 2);
    assert!(harness.lock().sent_as.is_empty());
    harness.lock().partial_listing = false;
    write(&harness, &main, 3, "third");
    until(&mut router, &harness, |h| h.sent_as.len() == 3);
    let sent = harness.lock().sent_as.clone();
    assert_eq!(sent, ["request-1", "request-2", "request-3"]);
    until(&mut router, &harness, |h| h.kept.is_empty());
    assert_eq!(master_launch_count(&harness), 0);
    assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
}

/// A Master whose terminal takes nothing yet refuses no message that its worker saves.
#[test]
fn the_main_chat_takes_a_message_before_the_master_takes_input() {
    let (_directory, harness, mut router) = giving_again();
    configure_master(&harness, &mut router);
    router.configure_master_start(true);
    router.tick().unwrap();
    let told = sent_text(&harness).len();
    harness.lock().fail_confirm_start = true;
    write(&harness, &destination(None), 1, "sentinel");
    until(&mut router, &harness, |h| h.sent_as.len() == 1);
    assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
}

/// What waits here for an agent whose worker saves goes there whatever the agent does, in order
/// with what comes after, up to one that worker does not save.
#[test]
fn what_waited_here_goes_to_the_worker_before_what_comes_after() {
    let (_directory, harness, mut router) = saving("running", None);
    harness.lock().agents[0]["state"] = json!("approval");
    harness.lock().agents[0]["saves_messages"] = json!(false);
    for (sequence, text) in [(1, "first"), (2, "second")] {
        say(&harness, &router, sequence, text);
        router.tick().unwrap();
    }
    assert_eq!(router.held_prompts["conversation-a"].len(), 2);
    assert!(harness.lock().sent_as.is_empty());
    harness.lock().agents[0]["saves_messages"] = json!(true);
    router.tick().unwrap();
    say(&harness, &router, 3, "third");
    until(&mut router, &harness, |h| h.sent_as.len() == 3);
    assert!(router.held_prompts.is_empty());
    assert_eq!(
        harness.lock().sent_as,
        ["request-1", "request-2", "request-3"]
    );
}

/// One its worker can't save keeps its place, and what came after it stays behind it.
#[test]
fn what_waited_behind_one_its_worker_cannot_save_stays_behind_it() {
    let (_directory, harness, mut router) = saving("running", None);
    harness.lock().agents[0]["state"] = json!("approval");
    harness.lock().agents[0]["saves_messages"] = json!(false);
    for (sequence, text) in [(1, "first"), (2, "/compact"), (3, "third")] {
        say(&harness, &router, sequence, text);
        router.tick().unwrap();
    }
    assert_eq!(router.held_prompts["conversation-a"].len(), 3);
    harness.lock().agents[0]["saves_messages"] = json!(true);
    until(&mut router, &harness, |h| h.sent_as.len() == 1);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().sent_as, ["request-1"]);
    let waits = &router.held_prompts["conversation-a"].updates;
    let waits: Vec<_> = waits.iter().map(|update| update.sequence).collect();
    assert_eq!(waits, [2, 3]);
}

/// The Master's restart ended it: a message in the main chat is saved by its worker, which starts
/// it, and no other Master is started.
#[test]
fn a_main_chat_message_during_the_masters_restart_is_saved() {
    let (_directory, harness, mut router) = saving("running", None);
    configure_master(&harness, &mut router);
    router.configure_master_start(true);
    router.tick().unwrap();
    ended(&harness, false);
    harness.lock().ended.insert("process-a".into(), "restarted");
    write(&harness, &destination(None), 1, "in the gap");
    until(&mut router, &harness, |h| h.sent_as.len() == 1);
    assert!(router.held_prompts.is_empty());
    assert_eq!(master_launch_count(&harness), 0);
}

/// One edited to a command before it is read again is not run late.
#[test]
fn a_message_edited_to_a_command_is_not_given_again() {
    let (directory, harness, router) = giving_again();
    say(&harness, &router, 1, "sentinel");
    let mut router = cut_short(&directory, &harness, router, 1);
    harness.lock().rich_updates[0].text = Some("/stop".into());
    until(&mut router, &harness, |h| {
        h.kept.is_empty() && !h.lost.is_empty()
    });
    let calls = harness.lock().calls.clone();
    let stops = ["interrupt_agent", "close_agent", "cancel_prompt"];
    assert!(
        calls
            .iter()
            .all(|(name, _)| !stops.contains(&name.as_str()))
    );
    let sent = sent_text(&harness);
    assert!(
        sent.iter().any(|said| said.contains("Send it again")),
        "{sent:?}"
    );
}

/// A `/stop` that comes before the agents can be listed takes back what was left too, also in the
/// main chat, whose agent nothing names then.
#[test]
fn a_stop_while_no_agent_is_listed_drops_what_was_left() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_OWED_AGAIN_MS", "1") };
    for main in [false, true] {
        let (directory, harness, mut router) = giving_again();
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        let chat = match main {
            true => destination(None),
            false => router.state.topics[0].destination.clone().unwrap(),
        };
        write(&harness, &chat, 1, "sentinel");
        let mut router = cut_short(&directory, &harness, router, 1);
        router.has_master = true;
        harness.lock().fail_discovery = true;
        write(&harness, &chat, 2, "/stop");
        // Its worker answers meanwhile that it has none of it.
        for _ in 0..10 {
            let _ = router.tick();
            // sleep-ok: a window in which the message must not be given again.
            std::thread::sleep(Duration::from_millis(5));
        }
        harness.lock().fail_discovery = false;
        until(&mut router, &harness, |h| h.kept.is_empty());
        for _ in 0..3 {
            router.tick().unwrap();
        }
        let sent = harness.lock().sent_as.clone();
        assert!(sent.is_empty(), "main {main}: {sent:?}");
    }
}

/// What its worker lists under the same id in another conversation is not this message.
#[test]
fn a_message_of_another_conversation_does_not_stand_for_this_one() {
    let (directory, harness, router) = giving_again();
    say(&harness, &router, 1, "sentinel");
    let mut router = cut_short(&directory, &harness, router, 1);
    harness.lock().prompts =
        vec![json!({"prompt":"request-1","conversation_key":"conversation-b","delivery":"read"})];
    until(&mut router, &harness, |h| h.sent_as == ["request-1"]);
}

/// An answer or a command is never done twice: a restart gives neither again.
#[test]
fn a_command_is_not_kept_by_its_platform() {
    let (_directory, harness, mut router) = giving_again();
    say(&harness, &router, 1, "/status");
    let update = harness.lock().rich_updates[0].clone();
    router.owe(&update);
    let mut answer = update.clone();
    answer.text = Some("yes".into());
    answer.reply_to = Some("7".into());
    router.owe(&answer);
    assert!(router.state.owed.is_empty());
}

/// An album cut short goes again whole, as one message.
#[test]
fn an_album_is_given_again_whole() {
    let (directory, harness, mut router) = giving_again();
    show(&harness, &router, 1..=2);
    for update in &mut harness.lock().rich_updates {
        update.request = Some("request-album".into());
    }
    say(&harness, &router, 3, "behind");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(harness.lock().sent_as.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    until(&mut router, &harness, |h| h.lost.len() == 3);
    quiet_album(&mut router);
    until(&mut router, &harness, |h| h.sent_as.len() == 2);
    assert_eq!(harness.lock().sent_as, ["request-album", "request-3"]);
    assert_eq!(went(&harness.lock()).len(), 2);
}
