//! The Master on one worker (once `tests/coordinator_master.py`): workers
//! A and B, each on a tmux server of its own with the fixture Master. A,
//! enrolled first, runs it: B's start_master starts it on A, B's command
//! feed reaches A's Master, and B's autostart starts none, the coordinator
//! down too. Naming B in `master_worker` moves it: B starts its own, A's is
//! left running and marked `master_moved`, and A's start_master reaches B.

use super::*;

const FEED: &str = "Vendetta command feed";
const CHATS: &str = "Chats";

/// The worker `worker` was told runs the Master.
fn told(worker: &Worker) -> Option<String> {
    let path = worker.state().join("coordinator/master.json");
    let master: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    master["name"].as_str().map(str::to_owned)
}

fn sessions(worker: &Worker) -> Vec<String> {
    worker
        .tmux(&["list-sessions", "-F", "#S"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn masters(worker: &Worker) -> Vec<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["master"] == true)
        .cloned()
        .collect()
}

/// What the coordinator knows worker `name`'s Master starts on.
fn starts(coordinator: &Coordinator, name: &str) -> Value {
    let path = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("workers.json");
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let workers = file["workers"].as_array().unwrap();
    let record = workers.iter().find(|record| record["name"] == name);
    let record = record.unwrap_or_else(|| panic!("no {name}: {file}"));
    json!({"harness": record["master_harness"], "logins": record["master_logins"]})
}

/// `worker`'s link ends and is made again, `meanwhile` run between.
fn relink(coordinator: &Coordinator, worker: &Worker, meanwhile: impl FnOnce()) {
    let is = |state: &str| {
        wait(
            || format!("not {state}: {}", worker.status()),
            || (worker.status()["state"] == state).then_some(()),
        );
    };
    coordinator.cut();
    is("unreachable");
    meanwhile();
    coordinator.restore();
    is("linked");
}

/// Its autostart's answer: why it starts none, if so.
fn elsewhere(worker: &Worker) -> Option<String> {
    worker
        .0
        .run(vendetta_agents::agents::master_start::elsewhere)
}

#[test]
fn the_master_runs_on_one_worker_and_moves_where_the_coordinator_names() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("COMMAND_URGENT", "500"),
        ("AGENT_SCAN", "250"),
    ]);
    let coordinator = Coordinator::start("");
    // The Master the fixture harness's program, as `[master.start] command` names it.
    let config = |dir: &std::path::Path| {
        format!(
            "[master.start]\ncommand = [{:?}]\n[harnesses]\ndefault = \"fixture\"\n",
            dir.join("agents/launch-fixture")
        )
    };
    let (a, b) = thread::scope(|scope| {
        // B's command mode, set by a scripted plugin as the apps' is.
        let b = |dir: &std::path::Path| {
            format!(
                "{}[plugins.scripted]\ncommand = [{:?}]\n",
                config(dir),
                dir.join("agents/launch-plugin")
            )
        };
        let (a, b) = (
            scope.spawn(move || Worker::with_tmux("a", None, config)),
            scope.spawn(move || Worker::with_tmux("b", None, b)),
        );
        (a.join().unwrap(), b.join().unwrap())
    });

    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    for worker in [&a, &b] {
        wait(
            || "each hears A, enrolled first, runs the Master".into(),
            || (told(worker).as_deref() == Some("a")).then_some(()),
        );
    }

    // B's autostart starts none; B's start_master starts A's, once.
    let why = elsewhere(&b).expect("B's autostart starts one");
    assert!(why.contains("master_elsewhere"), "{why}");
    assert!(!sessions(&b).contains(&CHATS.into()));
    let started = b.owner("start_master", json!({}));
    assert_eq!(started["created"], true, "{started}");
    assert!(sessions(&a).contains(&CHATS.into()), "{:?}", sessions(&a));
    assert!(!sessions(&b).contains(&CHATS.into()), "{:?}", sessions(&b));
    let on_a = wait(
        || "A lists its Master".into(),
        || masters(&a).into_iter().next(),
    );
    assert_eq!(
        on_a["cwd"],
        a.0.run(vendetta_protocol_rt::data_directory)
            .join("master")
            .to_str()
            .unwrap(),
        "{on_a}"
    );
    assert!(on_a["worker"].is_null(), "{on_a}");
    let from_b = wait(
        || "B lists A's Master as the Master".into(),
        || {
            masters(&b)
                .into_iter()
                .find(|agent| agent["worker"]["id"] == a_id.as_str())
        },
    );
    assert!(
        from_b["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:"),
        "{from_b}"
    );
    let again = b.owner("start_master", json!({}));
    assert_eq!(again["created"], false, "{again}");

    // B in command mode: its agent's question reaches the Master on A.
    let agent =
        b.0.start_agent_in_tmux(b.tmux_socket(), "Work", &b.0.dir, "b-agent");
    wait(
        || "B lists its agent".into(),
        || {
            b.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|listed| listed["pid"] == agent.pid && listed["session_id"] != "")
                .then_some(())
        },
    );
    let mode =
        b.0.plugin_call(Some((
            "set_command_mode",
            json!({"device": "phone", "on": true}),
        )))
        .unwrap();
    assert_eq!(mode["on"], true, "{mode}");
    // A worker keeps its notifications, the feed's source, while one subscribes.
    let _listening = b.0.subscribed(&[vendetta_protocol::Topic::Notifications]);
    let master = a.0.agent_at(on_a["pid"].as_u64().unwrap() as u32);
    let before = master.typed().len();
    // B's notifications saw it run: its question is a change they tell.
    b.0.status(&agent, json!({"state": "running", "detail": "Working"}));
    b.0.seen_running(&agent);
    b.0.status(
        &agent,
        json!({"state": "input", "question_pending": true, "detail": "FEED_FROM_B?"}),
    );
    let fed = wait(
        || "A's Master gets B's command feed".into(),
        || {
            let text = master.typed();
            let new = text.get(before..).unwrap_or_default().to_owned();
            (new.contains(FEED) && new.contains("FEED_FROM_B?")).then_some(new)
        },
    );
    assert!(!fed.contains("master_feed"), "{fed}");
    let refused = a
        .try_owner("master_feed", json!({"text": "x", "name": "Command feed"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("coordinator's link"),
        "{refused:#}"
    );

    // The coordinator down: B still starts none.
    coordinator.cut();
    wait(
        || "B sees the coordinator go".into(),
        || (b.status()["state"] == "unreachable").then_some(()),
    );
    let refused = b.try_owner("start_master", json!({})).unwrap_err();
    assert!(
        format!("{refused:#}").contains("master_unreachable"),
        "{refused:#}"
    );
    assert!(elsewhere(&b).is_some_and(|why| why.contains("master_elsewhere")));
    assert!(!sessions(&b).contains(&CHATS.into()));

    // Naming B moves it: B starts its own; A's stays, marked as moved.
    let path = coordinator
        .world
        .run(vendetta_base::settings::coordinator_file::config_path);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replacen(
            "[coordinator]\n",
            "[coordinator]\nmaster_worker = \"b\"\n",
            1,
        ),
    )
    .unwrap();
    coordinator.restore();
    for worker in [&a, &b] {
        wait(
            || "each hears B runs the Master".into(),
            || (told(worker).as_deref() == Some("b")).then_some(()),
        );
    }
    let moved = wait(
        || "A's old Master is marked master_moved".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["master_moved"] == true && agent["worker"].is_null())
                .cloned()
        },
    );
    assert!(moved["master"] != true, "{moved}");
    assert_eq!(moved["pid"], on_a["pid"], "{moved}");
    let started = b.owner("start_master", json!({}));
    assert_eq!(started["created"], true, "{started}");
    assert!(sessions(&b).contains(&CHATS.into()), "{:?}", sessions(&b));
    // B's own start confirms first: until then a second is refused, not replayed.
    wait(
        || "B lists its own Master".into(),
        || {
            masters(&b)
                .iter()
                .any(|agent| agent["worker"].is_null())
                .then_some(())
        },
    );
    let reached = wait(
        || "A's start_master reaches B's Master".into(),
        || match a.try_owner("start_master", json!({})) {
            Err(error) if format!("{error:#}").contains("already in progress") => None,
            answered => Some(answered.unwrap()),
        },
    );
    assert_eq!(reached["created"], false, "{reached}");
    wait(
        || "A lists B's Master as the Master".into(),
        || {
            masters(&a)
                .iter()
                .any(|agent| agent["worker"]["id"] == b_id.as_str())
                .then_some(())
        },
    );
}

/// A worker whose Master starts on the harness `routed`.
const ROUTED: &str = "[master.start]\nharness = \"routed\"\n\
                      [harnesses.routed]\ncommand = [\"/bin/true\"]\n";
const PROXY: &str = "[plugins.claude-proxy]\ncommand = [\"cat\"]\n";

/// #473: which worker runs the Master follows what each one's Master starts
/// on, as its logins and config change while linked.
#[test]
fn the_master_moves_as_what_a_linked_workers_starts_on_changes() {
    timers(&[("COORDINATOR_POLL", "50"), ("CLAUDE_SOURCES", "50")]);
    // No Master on `a` on a Codex login of its own.
    let coordinator = Coordinator::start(&format!(
        "{PROXY}[[placement]]\ndeny = \"routed\"\non = {{ worker = \"a\" }}\n\
         login = {{ codex = \"own\" }}\n"
    ));
    let (a, b) = (Worker::start("a", ROUTED), Worker::start("b", ROUTED));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let runs = |name: &str, why: &str| {
        for worker in [&a, &b] {
            wait(
                || format!("{why}: {name} runs the Master, not {:?}", told(worker)),
                || (told(worker).as_deref() == Some(name)).then_some(()),
            );
        }
    };
    runs("a", "it may take the coordinator's Codex login");

    let says = |codex: bool| {
        let report =
            json!({"source": {"present": true, "codex": {"present": codex}}, "targets": []});
        let report = serde_json::from_value(report).unwrap();
        a.0.run(|| vendetta_people::claude_proxy::report(&report, true))
            .unwrap();
    };
    says(false);
    runs("b", "the coordinator has no Codex login, so a's is its own");
    says(true);
    runs("a", "the coordinator has one again");
    says(false);
    runs("b", "and none again");

    let saved = std::fs::read_to_string(a.0.config()).unwrap();
    std::fs::write(
        a.0.config(),
        saved.replacen("harness = \"routed\"", "harness = \"fixture\"", 1),
    )
    .unwrap();
    runs("a", "its Master starts on a harness no rule denies");
}

/// What a worker's Master starts on is told the same by a link's hello as
/// after it, and over one made while its config cannot be loaded: a relink
/// moves no Master.
#[test]
fn a_relink_says_the_same_of_what_the_master_starts_on() {
    timers(&[("COORDINATOR_POLL", "50"), ("CLAUDE_SOURCES", "50")]);
    let coordinator = Coordinator::start(PROXY);
    let worker = Worker::start("w", ROUTED);
    worker.join(&coordinator, "w");
    let codex = json!({"provider": "codex", "source": "coordinator"});
    let known = wait(
        || {
            let known = starts(&coordinator, "w");
            format!("the coordinator's login is not known: {known}")
        },
        || {
            let known = starts(&coordinator, "w");
            let offered = known["logins"]["offered"].as_array()?.contains(&codex);
            offered.then_some(known)
        },
    );
    relink(&coordinator, &worker, || {
        let hello = worker
            .0
            .run(|| crate::worker::coordinator::master_start(worker.0.config()));
        assert_eq!(serde_json::to_value(hello).unwrap(), known);
        let saved = std::fs::read_to_string(worker.0.config()).unwrap();
        let broken = saved.replacen("harness = \"routed\"", "harness = 7", 1);
        assert_ne!(broken, saved);
        std::fs::write(worker.0.config(), broken).unwrap();
        let unreadable = worker
            .0
            .run(|| crate::worker::coordinator::master_start(worker.0.config()));
        assert_eq!(unreadable, None);
    });
    assert_eq!(starts(&coordinator, "w"), known);
}
