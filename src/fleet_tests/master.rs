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

/// Its autostart's answer: why it starts none, if so.
fn elsewhere(worker: &Worker) -> Option<String> {
    worker
        .0
        .run(vendetta_agents::agents::master_start::elsewhere)
}

/// #473: the coordinator picks by what the Master starts on now, not by what it
/// started on as its worker linked.
#[test]
fn another_master_harness_or_login_is_told_on_the_same_link() {
    timers(&[("COORDINATOR_POLL", "50"), ("HARNESSES", "600000")]);
    let coordinator = Coordinator::start("");
    let config = |harness: &str, login: &str| {
        format!(
            "[master.start]\nharness = \"{harness}\"\n[harnesses.routed]\n\
             command = [\"/usr/bin/true\"]\nlogin = \"{login}\"\n"
        )
    };
    let worker = Worker::start("w", &config("fixture", "codex"));
    let id = worker.join(&coordinator, "w");
    let joined = std::fs::read_to_string(worker.0.config()).unwrap();
    let said = || {
        let path = coordinator
            .world
            .run(vendetta_coordinator::coordinator::state_directory)
            .join("workers.json");
        let kept: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let workers = kept["workers"].as_array()?;
        let record = workers.iter().find(|record| record["id"] == id.as_str())?;
        Some((
            record["master_harness"].as_str()?.to_owned(),
            record["master_logins"]["pick"].as_str().map(str::to_owned),
        ))
    };
    let expect = |harness: &str, login: Option<&str>| {
        let wanted = (harness.to_owned(), login.map(str::to_owned));
        wait(
            || format!("the coordinator has {:?}, not {wanted:?}", said()),
            || (said().as_ref() == Some(&wanted)).then_some(()),
        );
    };
    expect("fixture", None);
    // The coordinator lists it linked a moment before it says so itself.
    wait(
        || format!("it says it is linked: {}", worker.status()),
        || (worker.status()["state"] == "linked").then_some(()),
    );
    let since = worker.status()["since_ms"].clone();
    for login in ["codex", "google"] {
        let text = joined.replace(&config("fixture", "codex"), &config("routed", login));
        assert_ne!(text, joined);
        std::fs::write(worker.0.config(), text).unwrap();
        worker.call("config_reload", json!({}));
        expect("routed", Some(login));
    }
    assert_eq!(worker.status()["state"], "linked");
    assert_eq!(worker.status()["since_ms"], since, "it linked again");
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
