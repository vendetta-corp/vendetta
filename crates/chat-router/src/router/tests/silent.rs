//! Agents of a sandbox that hangs: its reads hold up no other chat, what the
//! owner sends them is always tried, and they are read again as soon as
//! anything shows that it is back.

use super::*;
use crate::inbox::Inbox;
use vendetta_protocol::Event;

const THEIRS: [&str; 3] = ["sandbox-170", "sandbox-171", "sandbox-172"];

/// How many reads `agent` was asked for since `from`.
fn reads(harness: &Arc<Mutex<Harness>>, agent: &str, from: usize) -> usize {
    harness.lock().calls[from..]
        .iter()
        .filter(|(name, args)| super::super::is_observation(name) && args["id"] == agent)
        .count()
}

/// An agent here and three in a sandbox, all shown.
fn with_a_sandbox() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", false);
    let own = harness.lock().agents[0].clone();
    let there = |pid: u32| {
        let mut agent = super::sandbox_agents::sandbox_agent("idle", pid);
        let session = format!("session-{pid}");
        let conversation =
            vendetta_protocol::conversation_key("boot", "claude", pid, "9", &session);
        agent["session_id"] = json!(session);
        agent["conversation_key"] =
            json!(vendetta_protocol::sandbox_key("groceries", &conversation).unwrap());
        agent
    };
    harness.lock().agents = vec![own, there(170), there(171), there(172)];
    router.tick().unwrap();
    router.tick().unwrap();
    let from = harness.lock().calls.len();
    router.tick().unwrap();
    for id in THEIRS {
        assert!(reads(&harness, id, from) > 0, "{id}");
    }
    (directory, harness, router)
}

/// No read of theirs is answered, nor whether their sandbox is there.
fn hang(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    router.silent.slow = Duration::ZERO;
    router.silent.lately = Duration::ZERO;
    harness.lock().silent = THEIRS.map(str::to_owned).into();
}

fn never_asked_beside() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ASK_MS", "3600000") };
}

fn chat(router: &Router, session: &str) -> Destination {
    let mut topics = router.state.topics.iter();
    let topic = topics.find(|topic| topic.conversation_key.contains(session));
    topic.unwrap().destination.clone().unwrap()
}

#[test]
fn agents_of_a_place_that_hangs_are_left_alone_and_the_others_read_on() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    let own = harness.lock().agents[0]["id"].as_str().unwrap().to_owned();
    hang(&harness, &mut router);
    let from = harness.lock().calls.len();
    for _ in 0..5 {
        router.tick().unwrap();
    }
    let asked: usize = THEIRS.iter().map(|id| reads(&harness, id, from)).sum();
    assert_eq!(asked, 1);
    assert!(reads(&harness, &own, from) >= 5);
}

/// Each worker is a place of its own: one that hangs holds up no read of another's.
#[test]
fn a_worker_that_hangs_holds_up_its_own_chats_alone() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    let on = ["1", "1", "2"].map(|id| id.repeat(16));
    for (agent, worker) in harness.lock().agents[1..].iter_mut().zip(&on) {
        for field in ["process_key", "conversation_key"] {
            let key = agent[field].as_str().unwrap();
            agent[field] = json!(vendetta_protocol::worker_key(worker, key).unwrap());
        }
    }
    router.tick().unwrap();
    router.tick().unwrap();
    hang(&harness, &mut router);
    harness.lock().silent.remove(THEIRS[2]);
    let from = harness.lock().calls.len();
    for _ in 0..5 {
        router.tick().unwrap();
    }
    let asked = |id: &str| reads(&harness, id, from);
    assert_eq!(asked(THEIRS[0]) + asked(THEIRS[1]), 1);
    assert!(asked(THEIRS[2]) >= 5);
}

/// The prompts a chat still lacks are read by the tick too, those of a place that rests not.
#[test]
fn prompts_still_to_be_shown_are_not_asked_of_a_place_that_hangs() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    harness.lock().wants_history = true;
    router.tick().unwrap();
    let lack = |router: &mut Router| {
        let agents = harness.lock().agents.clone();
        let keys = agents
            .iter()
            .map(|agent| agent["conversation_key"].as_str());
        router
            .histories
            .skipped
            .extend(keys.map(|key| key.unwrap().to_owned()));
        let from = harness.lock().calls.len();
        router.tick().unwrap();
        let harness = harness.lock();
        let asked = harness.calls[from..]
            .iter()
            .filter(|(name, args)| name == "read_agent_history" && args["limit"].is_u64());
        asked
            .map(|(_, args)| args["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(lack(&mut router).len(), 1 + THEIRS.len());
    hang(&harness, &mut router);
    let own = harness.lock().agents[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(lack(&mut router), [own]);
}

/// What an agent that is back wrote is shown at once, whatever tells of it.
#[test]
fn a_rest_ends_with_the_first_sign_of_life() {
    never_asked_beside();
    type Sign = fn(&Arc<Mutex<Harness>>, &mut Router, &Inbox);
    let signs: [(&str, Sign); 4] = [
        ("the owner writes to it", |harness, router, _| {
            let mut incoming = rich_update(1, chat(router, "session-172"));
            incoming.text = Some("Are you there?".into());
            harness.lock().rich_updates.push(incoming);
            router.tick().unwrap();
            let sent = mutations(harness);
            assert_eq!(sent.last().unwrap().1["text"], "Are you there?");
        }),
        ("it wrote", |harness, _, inbox| {
            let process_key = harness.lock().agents[3]["process_key"].clone();
            inbox.push(Event::Transcript {
                process_key: process_key.as_str().unwrap().to_owned(),
            });
        }),
        ("it changed, or its link is new", |harness, _, inbox| {
            harness.lock().agents[3]["updated_ms"] = json!(77);
            inbox.push(Event::Agents);
        }),
        ("a call about it was answered", |_, router, _| {
            router
                .call(
                    "read_agent",
                    json!({"id": "sandbox-172", "lines": 1, "check_input": true}),
                )
                .unwrap();
        }),
    ];
    for (what, sign) in signs {
        let (_directory, harness, mut router) = with_a_sandbox();
        let inbox = Arc::new(Inbox::default());
        router.set_inbox(inbox.clone());
        hang(&harness, &mut router);
        for _ in 0..3 {
            router.tick().unwrap();
        }
        harness.lock().silent.clear();
        let from = harness.lock().calls.len();
        router.tick().unwrap();
        assert_eq!(reads(&harness, "sandbox-172", from), 0, "it rests: {what}");

        sign(&harness, &mut router, &inbox);
        router.tick().unwrap();
        let read = harness.lock().calls[from..]
            .iter()
            .any(|(name, args)| name == "read_agent_messages" && args["id"] == "sandbox-172");
        assert!(read, "{what}");
    }
}

/// Nothing tells of one that is back and has nothing to say: it is asked beside
/// the router, which hears of it at once.
#[test]
fn a_place_that_is_back_is_found_without_any_sign() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ASK_MS", "20") };
    let (_directory, harness, mut router) = with_a_sandbox();
    let inbox = Arc::new(Inbox::default());
    router.set_inbox(inbox.clone());
    hang(&harness, &mut router);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let from = harness.lock().calls.len();
    let mut seen = inbox.generation();
    harness.lock().silent.clear();
    while reads(&harness, "sandbox-172", from) == 0 {
        let now = inbox.wait(seen, Duration::from_secs(20));
        assert_ne!(now, seen, "the router hears of it");
        seen = now;
        router.tick().unwrap();
    }
}

/// One agent whose own reads hang, while its sandbox answers for the others.
#[test]
fn an_agent_that_hangs_alone_rests_alone() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ASK_MS", "20") };
    let (_directory, harness, mut router) = with_a_sandbox();
    router.silent.slow = Duration::ZERO;
    harness.lock().silent_reads = THEIRS[..1].iter().map(|id| (*id).to_owned()).collect();
    let from = harness.lock().calls.len();
    let named = |agent: &str| -> Vec<String> {
        harness.lock().calls[from..]
            .iter()
            .filter(|(_, args)| args["id"] == agent)
            .map(|(name, _)| name.clone())
            .collect()
    };
    let asked = Instant::now();
    while named(THEIRS[1])
        .iter()
        .filter(|name| *name == "read_agent_messages")
        .count()
        < 4
    {
        assert!(asked.elapsed() < Duration::from_secs(20));
        router.tick().unwrap();
    }
    // Only the read it left unanswered, asked on beside the router.
    let mut names = named(THEIRS[0]);
    names.dedup();
    assert_eq!(names.len(), 1, "{names:?}");
}

/// A transcript may take long to arrive: one that did not says nothing of its agent, nor of
/// its place, and rests alone.
#[test]
fn a_transcript_that_does_not_arrive_rests_alone() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    router.silent.slow = Duration::ZERO;
    harness.lock().refuse_reads = Some("worker_uncertain: It takes long".into());
    // The transcripts asked for since `from`, and how many other reads there were.
    let asked = |from: usize| -> (Vec<String>, usize) {
        let harness = harness.lock();
        let theirs = harness.calls[from..].iter().filter(|(_, args)| {
            let id = args["id"].as_str();
            id.is_some_and(|id| THEIRS.contains(&id))
        });
        let (transcripts, others): (Vec<_>, Vec<_>) =
            theirs.partition(|(name, _)| name == "read_agent_messages");
        let id = |call: &(String, Value)| call.1["id"].as_str().unwrap().to_owned();
        (transcripts.into_iter().map(id).collect(), others.len())
    };
    let ticks = |router: &mut Router| {
        let from = harness.lock().calls.len();
        for _ in 0..4 {
            router.tick().unwrap();
        }
        asked(from)
    };
    let (transcripts, others) = ticks(&mut router);
    assert_eq!(transcripts, THEIRS);
    assert!(others >= 4 * THEIRS.len(), "{others}");
    // Its approvals are looked at meanwhile.
    harness.lock().approval_buttons = true;
    harness.lock().agents[1]["state"] = json!("approval");
    let from = harness.lock().calls.len();
    assert_eq!(ticks(&mut router).0, [""; 0]);
    let read = |name: &str| {
        let harness = harness.lock();
        let mut calls = harness.calls[from..].iter();
        calls.any(|(called, args)| called == name && args["id"] == THEIRS[0])
    };
    assert!(read("read_agent_approval"));
    harness.lock().agents[1]["state"] = json!("idle");

    // What the owner writes to one asks for its own again.
    let mut incoming = rich_update(1, chat(&router, "session-172"));
    incoming.text = Some("Are you there?".into());
    harness.lock().rich_updates.push(incoming);
    assert_eq!(ticks(&mut router).0, ["sandbox-172"]);

    // After a while each is asked for again, and rests longer.
    let over = |router: &mut Router| {
        for late in router.silent.late.values_mut() {
            late.until = Instant::now();
        }
    };
    over(&mut router);
    assert_eq!(ticks(&mut router).0, THEIRS);
    let rests = |router: &Router| {
        let mut rests: Vec<_> = router.silent.late.values().map(|late| late.rest).collect();
        rests.sort();
        rests
    };
    let minutes = |minutes: u64| [Duration::from_secs(60 * minutes); 3];
    assert_eq!(rests(&router), minutes(2));
    // Never for more than a few minutes.
    for _ in 0..2 {
        over(&mut router);
        assert_eq!(ticks(&mut router).0, THEIRS);
        assert_eq!(rests(&router), minutes(4));
    }

    // One that arrives is read at every tick again.
    over(&mut router);
    harness.lock().refuse_reads = None;
    assert_eq!(ticks(&mut router).0.len(), 4 * THEIRS.len());
    assert!(router.silent.late.is_empty());
}

/// A transcript its place left unanswered with everything else: the place rests, and once it
/// is back the transcript is read at once.
#[test]
fn a_transcript_of_a_place_that_hangs_is_read_as_it_is_back() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    router.silent.slow = Duration::ZERO;
    harness.lock().refuse_reads = Some("worker_uncertain: It hangs".into());
    harness.lock().silent_places = true;
    router.tick().unwrap();
    assert!(router.silent.late.is_empty());
    harness.lock().silent_places = false;
    harness.lock().refuse_reads = None;
    let process = harness.lock().agents[1]["process_key"].clone();
    router.silent.alive(process.as_str().unwrap());
    let from = harness.lock().calls.len();
    router.tick().unwrap();
    assert!(
        harness.lock().calls[from..]
            .iter()
            .any(|(name, args)| name == "read_agent_messages" && args["id"] == THEIRS[0])
    );
}

/// What a place just told of is read at once, with no question first.
#[test]
fn a_place_heard_from_just_now_is_not_asked_whether_it_is_there() {
    let (_directory, harness, mut router) = with_a_sandbox();
    let inbox = Arc::new(Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    router.silent.forget();
    let process_key = harness.lock().agents[3]["process_key"].clone();
    inbox.push(Event::Transcript {
        process_key: process_key.as_str().unwrap().to_owned(),
    });
    let from = harness.lock().calls.len();
    router.tick().unwrap();
    let calls = harness.lock().calls[from..].to_vec();
    assert!(calls.iter().any(|(name, _)| name == "read_agent_messages"));
    assert!(calls.iter().all(|(name, _)| name != "process_gone"));
}

/// A message that waits for its agent, as behind an approval, asks a place that
/// hangs no more than the rest of the tick does.
#[test]
fn a_held_message_waits_for_a_silent_place_without_asking_it() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    harness.lock().agents[3]["state"] = json!("approval");
    let mut incoming = rich_update(1, chat(&router, "session-172"));
    incoming.text = Some("Then the next one".into());
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    assert_eq!(router.held_prompts.len(), 1);
    harness.lock().agents[3]["state"] = json!("idle");
    hang(&harness, &mut router);
    router.tick().unwrap();
    router.tick().unwrap();
    let from = harness.lock().calls.len();
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(reads(&harness, "sandbox-172", from), 0);
    assert_eq!(router.held_prompts.len(), 1);

    harness.lock().silent.clear();
    let process = harness.lock().agents[3]["process_key"].clone();
    router.silent.alive(process.as_str().unwrap());
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness).last().unwrap().1["text"],
        "Then the next one"
    );
}

/// The three in the sandbox are Ana's, shared with the owner.
fn shared_by_ana(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    for agent in &mut harness.lock().agents[1..] {
        for field in ["process_key", "conversation_key"] {
            let key = agent[field].as_str().unwrap();
            agent[field] = json!(vendetta_protocol::peer_key("ana", key).unwrap());
        }
        agent["shared"] = json!({"by": "Ana", "person": "ana", "state": "linked"});
    }
    router.tick().unwrap();
    router.tick().unwrap();
}

/// What this worker answers of another person's agent by itself, or refuses as a share does
/// not offer it, is no sign of that person's machine.
#[test]
fn this_workers_own_answers_say_nothing_of_a_persons_machine() {
    never_asked_beside();
    let (_directory, harness, mut router) = with_a_sandbox();
    shared_by_ana(&harness, &mut router);
    router.silent.slow = Duration::ZERO;
    router.silent.forget();
    harness.lock().silent = THEIRS.map(str::to_owned).into();
    let theirs = router.discover().unwrap()[1].clone();
    router.reading(&theirs, |router| {
        let id = json!({"id": theirs.id});
        assert!(router.call("read_agent_approval", id.clone()).is_err());
        assert!(router.call("read_agent_messages", id).is_err());
    });
    let hung = |from: usize| harness.lock().hung[from..].to_vec();
    assert_eq!(hung(0), [("agent_info".to_owned(), theirs.id.clone())]);

    let gone = json!({"process_key": theirs.process_key});
    router.call("process_gone", gone).unwrap();
    router.tick().unwrap();
    assert_eq!(hung(1), []);
}

/// Another person's machine that hangs is asked about one of its agents, over and over, and
/// about none of the others.
#[test]
fn a_persons_machine_that_hangs_rests_as_a_whole() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ASK_MS", "20") };
    let (_directory, harness, mut router) = with_a_sandbox();
    shared_by_ana(&harness, &mut router);
    hang(&harness, &mut router);
    // The rest's own question comes round again and again.
    let asked = Instant::now();
    let hung = || harness.lock().hung.clone();
    while hung().len() < 12 {
        assert!(asked.elapsed() < Duration::from_secs(20), "{:?}", hung());
        router.tick().unwrap();
    }
    let agents: std::collections::HashSet<_> = hung().into_iter().map(|(_, id)| id).collect();
    assert_eq!(agents.len(), 1, "{:?}", hung());

    // Back, it is read again.
    let from = harness.lock().calls.len();
    harness.lock().silent.clear();
    while THEIRS.iter().any(|id| reads(&harness, id, from) == 0) {
        assert!(asked.elapsed() < Duration::from_secs(20));
        router.tick().unwrap();
    }
}
