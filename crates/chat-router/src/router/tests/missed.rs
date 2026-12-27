//! Which of the conversations that ended unseen get a chat, and what their computers are asked.

use super::*;
use crate::inbox::Inbox;
use vendetta_protocol::Event;

const B: &str = "ffeeddccbbaa9988";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The history entry of conversation `n`, over since `ago` milliseconds, its keys as `named`.
fn ended(n: usize, ago: i64, named: impl Fn(&str) -> String) -> Value {
    let session = format!("session-{n}");
    let conversation = vendetta_protocol::serialized_key("conversation", &["omp", &session]);
    let process =
        vendetta_protocol::serialized_key("process", &["boot", "omp", &n.to_string(), "1"]);
    json!({"id": format!("history-{n}"), "provider": "omp", "state": "idle", "title": format!("Chat {n}"),
        "conversation_key": named(&conversation), "process_key": named(&process), "session_id": session,
        "project": "project", "cwd": "/owned", "pane": "", "window": "", "tmux_session_id": "",
        "server_key": "", "exited": true, "observed": true, "resumed": false,
        "updated_ms": chrono::Utc::now().timestamp_millis() - ago})
}

fn on_b(key: &str) -> String {
    vendetta_protocol::worker_key(B, key).unwrap()
}

/// One that alex shares, of `project`.
fn shared(n: usize, ago: i64, project: &str) -> Value {
    let mut entry = ended(n, ago, |key| {
        vendetta_protocol::peer_key("alex", key).unwrap()
    });
    let key = entry["conversation_key"].clone();
    entry["project"] = json!(project);
    entry["shared"] = json!({"person": "alex", "by": "alex", "key": key, "state": "linked"});
    entry
}

/// A router that has seen `entries`, and its inbox.
fn seen(entries: Vec<Value>) -> (TempDir, Arc<Mutex<Harness>>, Router, Arc<Inbox>) {
    let (directory, harness, mut router) = platform_fixture("idle", false);
    let inbox = Arc::new(Inbox::default());
    router.set_inbox(inbox.clone());
    {
        let mut h = harness.lock();
        h.wants_history = true;
        h.history = entries;
    }
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(router.state.topics.len(), 1, "what ended before is no miss");
    (directory, harness, router, inbox)
}

/// The numbers of the conversations that got a chat.
fn chats(router: &Router) -> Vec<usize> {
    let topics = router.state.topics.iter().skip(1);
    let number = |key: &str| {
        key.split("session-")
            .nth(1)?
            .split('"')
            .next()?
            .parse()
            .ok()
    };
    topics
        .map(|topic| number(&topic.conversation_key).unwrap())
        .collect()
}

fn told(router: &mut Router, harness: &Arc<Mutex<Harness>>, inbox: &Inbox, entries: Vec<Value>) {
    harness.lock().history.extend(entries);
    inbox.push(Event::History);
    for _ in 0..7 {
        router.tick().unwrap();
    }
}

/// What a person shares was theirs before, project by project: only what runs is news.
#[test]
fn a_project_shared_later_brings_no_chats_of_what_ended_in_it() {
    let (_directory, harness, mut router, inbox) = seen(vec![
        ended(1, 5000, str::to_owned),
        shared(2, 5000, "first"),
    ]);
    let second = (3..23).map(|n| shared(n, 1000, "second")).collect();
    told(&mut router, &harness, &inbox, second);
    assert_eq!(chats(&router), [0; 0]);
    // This worker's own are none of theirs.
    told(
        &mut router,
        &harness,
        &inbox,
        vec![ended(30, 0, str::to_owned)],
    );
    assert_eq!(chats(&router), [30]);
}

/// Of a computer that was away for long, only the last day's.
#[test]
fn what_ended_more_than_a_day_ago_gets_no_chat() {
    let (_directory, harness, mut router, inbox) = seen(vec![ended(1, 30 * DAY_MS, on_b)]);
    let away = vec![
        ended(2, DAY_MS + 60_000, on_b),
        ended(3, DAY_MS - 60_000, on_b),
        ended(4, 0, on_b),
    ];
    told(&mut router, &harness, &inbox, away);
    assert_eq!(chats(&router), [3, 4]);
}

/// The history says all that a chat needs: its computer, which may hang by now, is not asked.
#[test]
fn a_computer_that_hangs_after_its_history_came_holds_up_nothing() {
    let (_directory, harness, mut router, inbox) = seen(vec![ended(1, 5000, on_b)]);
    router.silent.slow = Duration::ZERO;
    router.silent.lately = Duration::ZERO;
    let missed: Vec<Value> = (2..22).map(|n| ended(n, 1000, on_b)).collect();
    {
        let mut h = harness.lock();
        h.silent = (2..22).map(|n| format!("history-{n}")).collect();
        h.history_refusal = Some("worker_uncertain: Timed out".into());
    }
    let from = harness.lock().calls.len();
    told(&mut router, &harness, &inbox, missed);
    assert_eq!(chats(&router).len(), 20);
    let h = harness.lock();
    let of_b = h.calls[from..]
        .iter()
        .filter(|(name, args)| super::super::is_observation(name) && args.to_string().contains(B));
    let asked: Vec<_> = of_b.map(|(name, _)| name.as_str()).collect();
    // Only what reads histories beside the tick tries it.
    let beside = asked.iter().all(|name| *name == "list_history");
    assert!(beside && asked.len() <= 2, "{asked:?}");
    drop(h);
    assert!(router.state.topics[1..].iter().all(|topic| topic.closed));
}
