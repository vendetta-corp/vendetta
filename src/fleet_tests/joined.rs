//! The coordinator's own joined lists, as `vendetta coordinator compare`
//! tells of them: the same as one worker answers for the fleet, a worker that
//! is off or silent held apart, and nothing read of one that is loaded.

use super::*;
use vendetta_protocol::rpc::coordinator::{CALLS_PROTOCOL, Comparison, ListComparison};

fn compare(coordinator: &Coordinator) -> Result<Comparison> {
    let answer = coordinator.world.call("coordinator_compare", json!({}))?;
    Ok(serde_json::from_value(answer)?)
}

fn list<'a>(compared: &'a Comparison, name: &str) -> &'a ListComparison {
    let mut lists = compared.lists.iter();
    lists.find(|list| list.list == name).unwrap()
}

fn same(list: &ListComparison) -> bool {
    list.refused.is_none()
        && list.missing.is_empty()
        && list.extra.is_empty()
        && list.fields.is_empty()
}

fn key(name: &str) -> String {
    vendetta_protocol::conversation_key("boot", "claude", 7, "11", name)
}

const TITLE: &str = "a title nobody else reads";

/// What a worker with one agent and one ended conversation answers, of `name`.
fn lists(name: &str, method: &str) -> Result<Value> {
    let row = |own: &str, updated: i64| {
        let key = key(&format!("{name}-{own}"));
        json!({"id": "its own", "process_key": key, "conversation_key": key, "title": TITLE,
            "pid": 7, "pane": "%1", "provider": "claude", "updated_ms": updated})
    };
    Ok(match method {
        "list_agents" => json!({"agents": [row("live", 5)]}),
        "list_history" => json!({"entries": [row("live", 5), row("ended", 3)]}),
        "overview" => json!({"as_of_ms": 1, "attention": [], "running": [row("live", 5)],
            "ready": [], "ended": [row("ended", 3)], "schedules": {}, "tasks": {},
            "project_files": []}),
        "alerts" => json!({"alerts": [{"id": 4_000, "text": TITLE, "due_ms": 1}]}),
        "live" => json!({"activities": [{"id": "bake", "title": TITLE}]}),
        "agent_notes" => json!({"notes": []}),
        "list_projects" => json!({"projects": [], "runs": []}),
        "project_files" => json!({"files": []}),
        "hello" => json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
            "build": {"version": "0"}}),
        _ => bail!("{name} serves no {method}"),
    })
}

/// Counts what `name` is asked, and answers as [`lists`] once `first` let it.
fn counting(
    name: &'static str,
    first: impl Fn(&str) + Send + Sync + 'static,
) -> (Answer, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let answer: Answer = Arc::new(move |method, _| {
        if method == "list_history" {
            count.fetch_add(1, Ordering::SeqCst);
        }
        first(method);
        lists(name, method)
    });
    (answer, asked)
}

const QUICK: &[(&str, &str)] = &[
    ("COORDINATOR_POLL", "200"),
    ("COMPARE_APART", "1500"),
    ("AGENT_SCAN", "250"),
];
const CALM: &[(&str, &str)] = &[("VENDETTA_TEST_JOINED_LOAD", "none")];

#[test]
fn the_joined_lists_are_what_one_worker_answers_for_the_fleet() {
    timers(QUICK);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("README.md", "x\n")]);
    let coordinator = Coordinator::start_with("", CALM);
    let (a, b) = thread::scope(|scope| {
        let start = |name: &'static str| {
            let forge = &forge;
            scope.spawn(move || Worker::with_tmux(name, Some(forge), |_| String::new()))
        };
        let (a, b) = (start("a"), start("b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    for worker in [&a, &b] {
        let checkout = worker.0.dir.join("shop");
        forge.clone(&url, &checkout);
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
        let at_ms = vendetta_protocol::now_ms_i64() + 3_600_000;
        worker.owner("alert", json!({"text": TITLE, "at_ms": at_ms}));
    }
    let lab = StandIn::join(&coordinator, "lab");
    let link = lab.link(&coordinator, counting("lab", |_| {}).0);

    let compared = wait(
        || format!("{:#?}", compare(&coordinator)),
        || {
            let compared = compare(&coordinator).unwrap();
            let agents = list(&compared, "list_agents").today == 3;
            (agents && compared.lists.iter().all(same)).then_some(compared)
        },
    );
    assert_eq!(compared.relay, a_id);
    for (name, rows) in [("list_agents", 3), ("alerts", 3), ("live", 1)] {
        let list = list(&compared, name);
        assert_eq!(
            (list.today, list.joined, list.apart),
            (rows, rows, 0),
            "{list:?}"
        );
    }
    assert!(list(&compared, "list_history").joined >= 4);
    assert!(list(&compared, "list_projects").joined >= 1);
    assert!(compared.lists.iter().all(|list| list.behind.is_empty()));
    let read: Vec<_> = compared.reads.keys().cloned().collect();
    let mut all = vec![a_id, b_id, lab.id.clone()];
    all.sort();
    assert_eq!(read, all);

    // Off, its rows stay as they were, with the time, and are held apart.
    let before = vendetta_protocol::now_ms_i64();
    link.close();
    let compared = wait(
        || format!("{:#?}", compare(&coordinator)),
        || {
            let compared = compare(&coordinator).unwrap();
            let apart = list(&compared, "list_agents").apart == 1;
            (apart && compared.lists.iter().all(same)).then_some(compared)
        },
    );
    for name in ["list_agents", "list_history"] {
        let list = list(&compared, name);
        let [behind] = &list.behind[..] else {
            panic!("{list:?}");
        };
        assert_eq!(behind.id, lab.id);
        assert!(behind.as_of_ms.is_some_and(|at| at > before - 120_000));
        assert!(list.joined > list.today, "{list:?}");
    }
    let said = serde_json::to_string(&compared).unwrap();
    assert!(!said.contains(TITLE), "{said}");
}

#[test]
fn a_silent_worker_holds_up_no_others_rows_and_is_asked_no_more() {
    timers(&[
        ("JOINED_ANSWER", "600"),
        ("JOINED_SLOW", "500"),
        ("JOINED_EVERY", "200"),
        ("COMPARE_APART", "300"),
    ]);
    let coordinator = Coordinator::start_with("", CALM);
    // It answers for itself alone: the rest is the joined lists' own.
    let one = StandIn::join(&coordinator, "one");
    let (answer, _) = counting("one", |_| {});
    let _one = one.link(&coordinator, answer);
    let silent = StandIn::join(&coordinator, "silent");
    // It answers once this ends.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let (answer, asked) = counting("silent", move |method| {
        if method != "list_agents" {
            let _ = held.lock().unwrap().recv();
        }
    });
    let _silent = silent.link(&coordinator, answer);
    let _release = release;

    let compared = compare(&coordinator).unwrap();
    let history = list(&compared, "list_history");
    assert!(same(history), "{history:?}");
    assert_eq!((history.today, history.joined), (2, 2));
    let [behind] = &history.behind[..] else {
        panic!("{history:?}");
    };
    assert_eq!((&behind.id, behind.as_of_ms), (&silent.id, None));
    // Its first silence was its last question, however often the rest is read.
    let questions = compared.reads[&silent.id].asked;
    assert_eq!(questions, 1, "{compared:#?}");
    assert!(compared.reads[&one.id].asked >= 7);
    // sleep-ok: its lists are due every 200 ms, and none may be asked for.
    thread::sleep(Duration::from_secs(1));
    assert!(asked.load(Ordering::SeqCst) <= 1);
}

/// The overview shows each worker's project files too, so it is as old as they
/// are.
#[test]
fn an_overview_is_old_when_a_workers_project_files_are() {
    timers(&[("COMPARE_APART", "300")]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link(&coordinator, counting("one", |_| {}).0);
    let refusing = StandIn::join(&coordinator, "refusing");
    let answer: Answer = Arc::new(|method, _| match method {
        "project_files" => bail!("refused"),
        _ => lists("refusing", method),
    });
    let _refusing = refusing.link(&coordinator, answer);
    let compared = compare(&coordinator).unwrap();
    let behind = |name| &list(&compared, name).behind[..];
    let [files] = behind("project_files") else {
        panic!("{compared:#?}");
    };
    assert_eq!(files.id, refusing.id);
    assert!(files.why.is_some() && files.as_of_ms.is_none());
    assert_eq!(behind("overview"), behind("project_files"));
    assert!(behind("list_history").is_empty());
}

/// Nobody compares again: the readers go on by themselves.
#[test]
fn a_slow_worker_is_read_again_later_and_one_that_joins_is_read_too() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("JOINED_SLOW", "500"),
        ("JOINED_RELIEF", "300"),
        ("JOINED_EVERY", "200"),
        ("COMPARE_APART", "300"),
    ]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    let first = AtomicBool::new(true);
    let (answer, asked) = counting("one", move |method| {
        if method != "list_agents" && first.swap(false, Ordering::SeqCst) {
            // sleep-ok: a worker that takes longer than JOINED_SLOW.
            thread::sleep(Duration::from_millis(700));
        }
    });
    let _one = one.link(&coordinator, answer);
    compare(&coordinator).unwrap();
    let before = asked.load(Ordering::SeqCst);
    wait(
        || "the slow one is not read again".into(),
        || (asked.load(Ordering::SeqCst) > before + 1).then_some(()),
    );
    let late = StandIn::join(&coordinator, "late");
    let (answer, asked) = counting("late", |_| {});
    let _late = late.link(&coordinator, answer);
    wait(
        || "the one that joined is not read".into(),
        || (asked.load(Ordering::SeqCst) > 0).then_some(()),
    );
}

/// An answer that comes after `compare` gave up on it is not taken for the
/// next list's.
#[test]
fn a_late_answer_is_not_the_next_lists() {
    timers(&[("COMPARE_ANSWER", "1000"), ("COMPARE_APART", "300")]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    // The reader's question is the first, `compare`'s the second.
    let nth = AtomicUsize::new(0);
    let (answer, _) = counting("one", move |method| {
        if method == "list_history" && nth.fetch_add(1, Ordering::SeqCst) == 1 {
            // sleep-ok: an answer later than COMPARE_ANSWER.
            thread::sleep(Duration::from_millis(1_500));
        }
    });
    let _one = one.link(&coordinator, answer);
    let compared = compare(&coordinator).unwrap();
    assert!(list(&compared, "list_history").refused.is_some());
    for (name, rows) in [("overview", 3), ("alerts", 1), ("live", 1)] {
        let list = list(&compared, name);
        assert!(same(list), "{list:?}");
        assert_eq!(list.today, rows, "{list:?}");
    }
}

/// One that slept through an update is asked nothing, and named for that: not
/// as one that is off, nor as one with no rows.
#[test]
fn a_worker_that_needs_the_update_is_held_apart_and_not_asked() {
    timers(&[("COMPARE_APART", "300")]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link(&coordinator, counting("one", |_| {}).0);
    let old = StandIn::join(&coordinator, "old");
    let (answer, asked) = counting("old", |_| {});
    let slept = old.link_speaking(&coordinator, CALLS_PROTOCOL - 1, answer);
    let compared = compare(&coordinator).unwrap();
    for name in ["list_agents", "list_history"] {
        let list = list(&compared, name);
        assert!(same(list), "{list:?}");
        let [behind] = &list.behind[..] else {
            panic!("{list:?}");
        };
        assert_eq!(behind.id, old.id);
        let why = behind.why.as_deref().unwrap_or_default();
        assert!(why.starts_with("It needs the update"), "{why}");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    // Updated, it is read as the others are.
    drop(slept);
    let _linked = old.link(&coordinator, counting("old", |_| {}).0);
    wait(
        || format!("{:#?}", compare(&coordinator)),
        || {
            let compared = compare(&coordinator).unwrap();
            let history = list(&compared, "list_history");
            (history.behind.is_empty() && history.joined == 4).then_some(())
        },
    );
}

#[test]
fn a_change_is_read_again_and_a_title_that_differs_is_not_said() {
    timers(&[("COMPARE_APART", "300")]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    let turn = Arc::new(AtomicUsize::new(0));
    let count = turn.clone();
    let answer: Answer = Arc::new(move |method, _| {
        let mut answer = lists("one", method)?;
        if method == "list_history" {
            let title = format!("{TITLE} {}", count.fetch_add(1, Ordering::SeqCst));
            answer["entries"][0]["title"] = json!(title);
        }
        Ok(answer)
    });
    let link = one.link(&coordinator, answer);
    let compared = compare(&coordinator).unwrap();
    let history = list(&compared, "list_history");
    let wrapped = vendetta_protocol::worker_key(&one.id, &key("one-live")).unwrap();
    assert_eq!(
        history.fields,
        [("title".to_owned(), vec![wrapped])].into(),
        "{history:?}"
    );
    let said = serde_json::to_string(&compared).unwrap();
    assert!(!said.contains(TITLE), "{said}");

    // Its event has the list read again soon, and nothing else does.
    let asked = turn.load(Ordering::SeqCst);
    let began = Instant::now();
    link.instance
        .run(|| link.link.event(&vendetta_protocol::Event::History));
    wait(
        || "its history is not read again".into(),
        || (turn.load(Ordering::SeqCst) > asked).then_some(()),
    );
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_loaded_coordinator_reads_nothing() {
    timers(&[("JOINED_EVERY", "100")]);
    let full = [("VENDETTA_TEST_JOINED_LOAD", "full")];
    let coordinator = Coordinator::start_with("", &full);
    let one = StandIn::join(&coordinator, "one");
    let (answer, asked) = counting("one", |_| {});
    let _one = one.link(&coordinator, answer);
    let refused = compare(&coordinator).unwrap_err().to_string();
    assert!(
        refused.contains("busy: The coordinator is loaded"),
        "{refused}"
    );
    // sleep-ok: its lists are due every 100 ms, and none may be asked for.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn reading_ends_once_nobody_compares() {
    timers(&[
        ("JOINED_FOR", "1500"),
        ("JOINED_EVERY", "50"),
        ("COMPARE_APART", "100"),
    ]);
    let coordinator = Coordinator::start_with("", CALM);
    let one = StandIn::join(&coordinator, "one");
    let (answer, asked) = counting("one", |_| {});
    let _one = one.link(&coordinator, answer);
    assert!(same(list(&compare(&coordinator).unwrap(), "list_history")));
    wait(
        || "it is still read".into(),
        || {
            let before = asked.load(Ordering::SeqCst);
            // sleep-ok: read every 50 ms until it ends, so this long without is the end.
            thread::sleep(Duration::from_millis(500));
            (asked.load(Ordering::SeqCst) == before).then_some(())
        },
    );
    // The next comparison reads anew.
    let history = compare(&coordinator).unwrap();
    assert_eq!(list(&history, "list_history").joined, 2);
}
