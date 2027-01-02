//! The coordinator's app, answered from what every worker told (`joined.rs`)
//! and by the worker a call names (`app.rs`): with none, one or all linked.

use super::{
    app_delete::connect,
    contained::made,
    served::{bridge, bridged, bridged_until},
    *,
};
use vendetta_protocol::{Event, Topic, rpc::coordinator::WORKERS_PROTOCOL, worker_key};
use vendetta_protocol_rt::Client;

const QUICK: &[(&str, &str)] = &[
    ("COORDINATOR_POLL", "200"),
    ("AGENT_SCAN", "250"),
    ("ADOPT_DEVICES", "0"),
];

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
        "notifications" => json!({"notifications": []}),
        "harnesses" => json!({"harnesses": []}),
        "pictures" => json!({"pictures": [{"conversation_key": key(&format!("{name}-live")),
            "picture": format!("drawn-{name}")}]}),
        "picture_read" | "cancel_alert" | "agent_info" => json!({"id": "its own", "by": name}),
        "subscribe" | "set_services" => json!({}),
        "teams" => json!({"teams": [], "by": name}),
        "hello" => json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
            "build": {"version": "0"}}),
        _ => bail!("{name} serves no {method}"),
    })
}

/// Answers as [`lists`], for `name`.
fn listing(name: &'static str) -> Answer {
    Arc::new(move |method, _| lists(name, method))
}

/// The rows of `method`'s `list`, by whose worker and title.
fn rows(app: &Client, method: &str, list: &str) -> Vec<Value> {
    let listed = app.call(method, json!({})).unwrap();
    listed[list].as_array().unwrap().clone()
}

/// How many rows of `list` each worker has, by its name.
fn on(rows: &[Value]) -> std::collections::BTreeMap<String, usize> {
    let mut on = std::collections::BTreeMap::new();
    for row in rows {
        *on.entry(row["worker"]["name"].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    on
}

fn counts(said: &[(&str, usize)]) -> std::collections::BTreeMap<String, usize> {
    let said = said.iter();
    said.map(|(name, rows)| ((*name).to_owned(), *rows))
        .collect()
}

/// Waits until `list` of `method` has as many rows of each worker as `said`.
fn has(app: &Client, method: &str, list: &str, said: &[(&str, usize)]) -> Vec<Value> {
    wait(
        || format!("{method}: {:#?}", rows(app, method, list)),
        || {
            let rows = rows(app, method, list);
            (on(&rows) == counts(said)).then_some(rows)
        },
    )
}

fn refused(app: &Client, method: &str, params: Value) -> String {
    format!("{:#}", app.call(method, params).unwrap_err())
}

/// What an app hears last of a coordinator that stops in order: nothing of the
/// computers whose links end with it, and the answer to a call on its way.
#[test]
fn a_coordinator_that_stops_tells_its_app_of_no_computer_that_goes() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    // An app takes a while to end: this one until the test lets it.
    let ends = scratch.path().join("ends");
    let (coordinator, socket) = bridged_until(scratch.path(), "app", Some(&ends));
    let lab = StandIn::join(&coordinator, "lab");
    let (asked, answers) = (
        Arc::new(AtomicBool::new(false)),
        ends.with_extension("answers"),
    );
    let (heard, held) = (asked.clone(), answers.clone());
    let _link = lab.link_listing(
        &coordinator,
        Arc::new(move |method, _| {
            if method == "agent_info" {
                heard.store(true, Ordering::Release);
                while !held.exists() {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            lists("lab", method)
        }),
    );
    let app = connect(&socket);
    let agents = has(&app, "list_agents", "agents", &[("lab", 1)]);
    let calls = connect(&socket);
    let id = agents[0]["process_key"].clone();
    let state = || app.call("list_workers", json!({})).unwrap()["workers"][0]["state"].clone();
    assert_eq!(state(), "linked");
    app.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::Projects,
        Topic::ProjectFiles,
        Topic::Alerts,
        Topic::Live,
        Topic::Notifications,
        Topic::Notes,
        Topic::Sandboxes,
        Topic::Prompts,
        Topic::Workers,
        Topic::Resync,
    ])
    .unwrap();
    app.drain_events().unwrap();
    thread::scope(|scope| {
        let call = scope.spawn(|| calls.call("agent_info", json!({"conversation_key": id})));
        wait(
            || "the call is on its way".into(),
            || asked.load(Ordering::Acquire).then_some(()),
        );
        coordinator
            .world
            .run(vendetta_coordinator::coordinator::serve::stop);
        // Longer than a link's tick, which ends it. Its name, told at the tick
        // after it linked, may come yet: news of agents and history alone,
        // where one that goes is news of every list.
        let end = Instant::now() + Duration::from_millis(1500);
        while let Some(event) = app
            .next_event(end.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            assert!(matches!(event, Event::Agents | Event::History), "{event:?}");
        }
        assert_eq!(state(), "linked");
        assert_eq!(has(&app, "list_agents", "agents", &[("lab", 1)]).len(), 1);
        std::fs::write(&answers, "").unwrap();
        let answer = call.join().unwrap().unwrap();
        assert_eq!(answer["by"], "lab", "{answer}");
    });
    std::fs::write(&ends, "").unwrap();
    // Its connection ends, with nothing said before.
    wait(
        || "the app's connection ends".into(),
        || match app.next_event(Duration::from_millis(50)) {
            Ok(None) if app.closed() => Some(()),
            Ok(None) => None,
            Ok(Some(event)) => panic!("told {event:?}"),
            Err(_) => Some(()),
        },
    );
}

#[test]
fn the_app_reads_every_workers_rows_and_calls_go_to_the_worker_they_name() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    let (_, b_id) = (a.join(&coordinator, "a"), b.join(&coordinator, "b"));
    let _ours = a.0.start_agent(&a.0.dir, "ours");
    let theirs = b.0.start_agent(&b.0.dir, "theirs");
    for worker in [&a, &b] {
        let at_ms = vendetta_protocol::now_ms_i64() + 3_600_000;
        worker.owner("alert", json!({"text": TITLE, "at_ms": at_ms}));
    }
    let lab = StandIn::join(&coordinator, "lab");
    let link = lab.link_listing(&coordinator, listing("lab"));
    let app = connect(&socket);

    let all = [("a", 1), ("b", 1), ("lab", 1)];
    let agents = has(&app, "list_agents", "agents", &all);
    // As a worker lists the fleet, but that its own say their worker too.
    let own = a.call("list_agents", json!({}));
    let sorted = |rows: &[Value]| {
        let sessions = rows.iter().map(|row| row["title"].to_string());
        let mut sessions: Vec<_> = sessions.collect();
        sessions.sort();
        sessions
    };
    assert_eq!(sorted(&agents), sorted(own["agents"].as_array().unwrap()));
    wait(
        || "the history has them all".into(),
        || {
            let on = on(&rows(&app, "list_history", "entries"));
            (on.len() == 3 && on["lab"] == 2).then_some(())
        },
    );
    let one = app.call("list_history", json!({"limit": 1})).unwrap();
    assert_eq!(one["entries"].as_array().unwrap().len(), 1);
    let alerts = wait(
        || format!("{:?}", rows(&app, "alerts", "alerts")),
        || Some(rows(&app, "alerts", "alerts")).filter(|alerts| alerts.len() == 3),
    );
    let live = app.call("live", json!({})).unwrap();
    assert_eq!(live["activities"][0]["id"], format!("bake:{}", lab.id));
    // Drawn for that agent on its worker.
    let picture = wait(
        || "lab's agent has its picture".into(),
        || {
            let rows = rows(&app, "list_agents", "agents");
            let its = rows.iter().find(|row| row["worker"]["name"] == "lab")?;
            its["picture"].as_str().map(str::to_owned)
        },
    );
    let read = app.call("picture_read", json!({"id": picture})).unwrap();
    assert_eq!(read["by"], "lab");

    // By the handle a list gave, by its key, and with the app's own rights there.
    let of_b = agents.iter().find(|row| row["worker"]["id"] == *b_id);
    let of_b = of_b.unwrap();
    let info = app.call("agent_info", json!({"id": of_b["id"]})).unwrap();
    let by_key = json!({"conversation_key": of_b["conversation_key"]});
    let same = app.call("agent_info", by_key.clone()).unwrap();
    for info in [&info, &same] {
        assert!(
            !info.to_string().contains("\"vendetta:conversation"),
            "{info}"
        );
    }
    let found = app.call("list_history", by_key).unwrap();
    assert_eq!(found["entries"][0]["worker"]["id"], *b_id, "{found}");
    let closed = app.call("close_agent", json!({"id": of_b["id"]})).unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    assert_eq!(closed["id"].is_null(), closed.get("id").is_none());
    assert!(!theirs.alive());
    let gone = refused(&app, "agent_info", json!({"id": "coordinator-x-9"}));
    assert!(gone.contains("refresh list_agents"), "{gone}");

    // Off, its rows go and the others' stay.
    let of_lab = agents.iter().find(|row| row["worker"]["name"] == "lab");
    let (of_lab, alert) = (
        of_lab.unwrap(),
        alerts.iter().find(|row| row["worker"] == *lab.id).unwrap(),
    );
    link.close();
    has(&app, "list_agents", "agents", &[("a", 1)]);
    let away = refused(&app, "agent_info", json!({"id": of_lab["id"]}));
    assert!(away.starts_with("worker_unreachable: lab"), "{away}");
    let away = refused(&app, "cancel_alert", json!({"id": alert["id"]}));
    assert_eq!(
        away,
        "worker_unreachable: lab: Not linked to the coordinator now"
    );
}

#[test]
fn an_alert_is_cancelled_by_either_number() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    let (a_id, b_id) = (a.join(&coordinator, "a"), b.join(&coordinator, "b"));
    let app = connect(&socket);
    let at_ms = vendetta_protocol::now_ms_i64() + 3_600_000;
    for (worker, id, plain) in [(&a, &a_id, true), (&a, &a_id, false), (&b, &b_id, false)] {
        worker.owner("alert", json!({"text": TITLE, "at_ms": at_ms}));
        let set = worker.call("alerts", json!({}))["alerts"].clone();
        let mut set = set.as_array().unwrap().iter();
        let mine = |alert: &&Value| alert["worker"].is_null() && alert["state"] != "cancelled";
        let own = set.find(mine).unwrap()["id"].clone();
        let waiting = || {
            let mut alerts = rows(&app, "alerts", "alerts");
            alerts.retain(|alert| alert["state"] != "cancelled");
            alerts
        };
        let shown = wait(
            || format!("{:?}", waiting()),
            || waiting().first()?["id"].as_u64(),
        );
        let marked = vendetta_coordinator::coordinator::joins::alert_id(id, own.as_u64().unwrap());
        let by = if plain { own.as_u64().unwrap() } else { marked };
        // The Master's worker's keep their own numbers, which phones hold.
        assert!(shown == by || *id == a_id, "{shown} {by}");
        let cancelled = app.call("cancel_alert", json!({"id": by})).unwrap();
        assert_eq!(cancelled["id"], by, "{cancelled}");
        wait(
            || format!("{:?}", waiting()),
            || waiting().is_empty().then_some(()),
        );
    }
    let unknown = refused(&app, "cancel_alert", json!({"id": 1_u64 << 52}));
    assert!(unknown.starts_with("No alert"), "{unknown}");
}

#[test]
fn a_worker_that_tells_nothing_holds_up_no_others_rows() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link_listing(&coordinator, listing("one"));
    let silent = StandIn::join(&coordinator, "silent");
    let _silent = silent.link_telling(&coordinator, listing("silent"), false);
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("one", 1)]);
    has(&app, "list_history", "entries", &[("one", 2)]);
    // Its own are to come: what is missing is not gone.
    let listed = app.call("list_agents", json!({})).unwrap();
    assert_eq!(listed["partial"], true, "{listed}");
    let listed = app.call("list_history", json!({})).unwrap();
    assert_eq!(listed["incomplete"], true, "{listed}");
}

/// A coordinator that just started says that the agents of a computer which was linked
/// before may be missing: what is sent to one waits (`chat-router`, `unlisted.rs`).
#[test]
fn a_computer_not_back_yet_after_a_restart_has_its_agents_missing_not_gone() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let before = Coordinator::start("");
    let (here, late) = (
        StandIn::join(&before, "here"),
        StandIn::join(&before, "late"),
    );
    let links = [
        here.link_listing(&before, listing("here")),
        late.link_listing(&before, listing("late")),
    ];
    let state = vendetta_coordinator::coordinator::state_directory;
    let state = before.world.run(state);
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let world = crate::world::coordinator::Coordinator::start_on(
        "again",
        &super::served::of_coordinator(&toml),
        &[],
        |to| {
            std::fs::create_dir_all(to).unwrap();
            std::fs::copy(state.join("workers.json"), to.join("workers.json")).unwrap();
        },
    );
    drop(links);
    let after = Coordinator::of(world);
    let _here = here.link_listing(&after, listing("here"));
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("here", 1)]);
    let missing = || {
        let said = |method: &str, field: &str| app.call(method, json!({})).unwrap()[field] == true;
        [
            said("list_agents", "partial"),
            said("harnesses", "partial"),
            said("list_history", "incomplete"),
        ]
    };
    wait(
        || format!("{:?}", missing()),
        || (missing() == [true; 3]).then_some(()),
    );
    let link = late.link_listing(&after, listing("late"));
    has(&app, "list_agents", "agents", &[("here", 1), ("late", 1)]);
    let whole = || (missing() == [false; 3]).then_some(());
    wait(|| format!("{:?}", missing()), whole);
    // Away later, it is just off.
    drop(link);
    has(&app, "list_agents", "agents", &[("here", 1)]);
    wait(|| format!("{:?}", missing()), whole);
}

/// A person may share an agent with two of the owner's computers: it is one
/// agent, no other worker lists it, and the app alone hears that it changed.
#[test]
fn a_persons_agent_is_listed_once_and_only_the_app_hears_of_it() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let state = Arc::new(AtomicUsize::new(0));
    let shared = |name: &'static str, peer: &'static str| -> Answer {
        let key = vendetta_protocol::peer_key(peer, &key("theirs")).unwrap();
        let state = state.clone();
        Arc::new(move |method, _| {
            let mut answer = lists(name, method)?;
            // Its other lists stay: a worker rereads the overview by itself, and the others
            // hear of that one.
            let turn = match method {
                "list_agents" => state.load(Ordering::SeqCst),
                _ => 0,
            };
            let theirs = json!({"id": "", "process_key": key, "conversation_key": key,
                "title": format!("turn {turn}"),
                "provider": "claude", "updated_ms": 4});
            for list in ["agents", "entries", "running"] {
                if let Some(rows) = answer[list].as_array_mut() {
                    rows.push(theirs.clone());
                }
            }
            Ok(answer)
        })
    };
    let one = StandIn::join(&coordinator, "one");
    let first = one.link_listing(&coordinator, shared("one", "ana"));
    let two = StandIn::join(&coordinator, "two");
    let second = two.link_listing(&coordinator, shared("two", "anna"));
    first.tells();
    second.tells();

    // The Master's worker's own row of it is shown.
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("one", 2), ("two", 1)]);
    has(&app, "list_history", "entries", &[("one", 3), ("two", 2)]);
    let asked = json!({"method": "list_agents", "params": {}});
    let fleet = second.call("fleet_list", asked).unwrap().to_string();
    assert!(fleet.contains("one-live"), "{fleet}");
    assert!(!fleet.contains("theirs"), "{fleet}");

    // Nothing is under way any more.
    let follows = connect(&socket);
    follows.subscribe(&[Topic::Agents]).unwrap();
    while let Ok(Some(_)) = follows.next_event(Duration::from_millis(700)) {}
    second.events.lock().unwrap().clear();
    state.store(1, Ordering::SeqCst);
    first.tells();
    wait(
        || "the app hears that a person's agent changed".into(),
        || {
            let event = follows.next_event(Duration::from_millis(200));
            matches!(event, Ok(Some(Event::Agents))).then_some(())
        },
    );
    let rows = rows(&app, "list_agents", "agents");
    assert!(rows.iter().any(|row| row["title"] == "turn 1"), "{rows:?}");
    assert!(!second.events.lock().unwrap().contains(&Event::Agents));
}

/// One that slept through an update is named for that: not as one that is off,
/// nor left out unsaid.
#[test]
fn a_worker_that_needs_the_update_is_shown_as_that() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link_listing(&coordinator, listing("one"));
    let old = StandIn::join(&coordinator, "old");
    let slept = old.link_speaking(&coordinator, WORKERS_PROTOCOL - 1, listing("old"));
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("one", 1)]);
    let state = || {
        let listed = app.call("list_workers", json!({})).unwrap();
        let workers = listed["workers"].as_array().unwrap().clone();
        let its = workers.iter().find(|worker| worker["name"] == "old");
        its.unwrap()["state"].clone()
    };
    assert_eq!(state(), "needs_update");
    let conversation = worker_key(&old.id, &key("old-live")).unwrap();
    let named = json!({"conversation_key": conversation});
    let said = refused(&app, "agent_info", named.clone());
    assert!(said.contains("needs the update"), "{said}");

    // Updated, its rows are there as the others' are.
    drop(slept);
    let _linked = old.link_listing(&coordinator, listing("old"));
    has(&app, "list_agents", "agents", &[("old", 1), ("one", 1)]);
    has(&app, "list_history", "entries", &[("old", 2), ("one", 2)]);
    assert_eq!(state(), "linked");
    assert_eq!(app.call("agent_info", named).unwrap()["by"], "old");
}

/// With every computer off the app stays connected: it says what it serves and
/// what it follows, reads its lists, and is connected anew once one links.
#[test]
fn an_app_with_no_worker_linked_waits_for_one() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let link = one.link_listing(&coordinator, listing("one"));
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("one", 1)]);
    assert_eq!(app.call("teams", json!({})).unwrap()["by"], "one");
    link.close();
    wait(
        || "its connection ends with that worker's link".into(),
        || app.closed().then_some(()),
    );

    let app = connect(&socket);
    app.subscribe(&[Topic::Agents, Topic::Teams]).unwrap();
    app.call("set_services", json!({"services": []})).unwrap();
    let listed = app.call("list_agents", json!({})).unwrap();
    assert_eq!(listed["agents"], json!([]), "{listed}");
    let said = refused(&app, "teams", json!({}));
    assert!(said.starts_with("coordinator_unreachable: "), "{said}");
    assert!(!app.closed());
    let _link = one.link_listing(&coordinator, listing("one"));
    wait(|| "it connects anew".into(), || app.closed().then_some(()));
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("one", 1)]);
}

/// What a worker tells anew is in the app's lists by the time it hears of it.
#[test]
fn the_app_hears_of_a_change_once_its_lists_have_it() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let turn = Arc::new(AtomicUsize::new(0));
    let now = turn.clone();
    let answer: Answer = Arc::new(move |method, _| {
        let mut answer = lists("one", method)?;
        if method == "list_history" {
            answer["entries"][0]["title"] = json!(format!("turn {}", now.load(Ordering::SeqCst)));
        }
        Ok(answer)
    });
    let link = one.link_listing(&coordinator, answer);
    let app = connect(&socket);
    has(&app, "list_history", "entries", &[("one", 2)]);
    app.subscribe(&[Topic::History]).unwrap();
    while let Ok(Some(_)) = app.next_event(Duration::from_millis(700)) {}
    turn.store(1, Ordering::SeqCst);
    link.happened(Event::History);
    let heard = app.next_event(Duration::from_secs(10)).unwrap();
    assert_eq!(heard, Some(Event::History));
    let rows = rows(&app, "list_history", "entries");
    assert!(rows.iter().any(|row| row["title"] == "turn 1"), "{rows:?}");
}

/// The link goes while B stops its agent for the app: the coordinator asks B
/// again once it is back, and the app hears of the stop B made once.
#[test]
fn a_call_of_the_apps_cut_off_is_asked_again_and_runs_once() {
    timers(QUICK);
    timers(&[("CLOSE_EXIT", "15000")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    // Its answer about the rest never matters here.
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link_listing(&coordinator, listing("one"));
    let b = Worker::start("b", "");
    b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "theirs");
    let app = connect(&socket);
    let rows = has(&app, "list_agents", "agents", &[("b", 1), ("one", 1)]);
    let its = rows
        .iter()
        .find(|row| row["worker"]["name"] == "b")
        .unwrap();
    let stops = || {
        let saved = std::fs::read(b.state().join("requests.json")).unwrap_or_default();
        let saved: Vec<Value> = serde_json::from_slice(&saved).unwrap_or_default();
        let stops = saved.iter().filter(|one| one["method"] == "close_agent");
        stops.count()
    };
    let pid = i32::try_from(agent.pid).unwrap();
    // It ends only once it runs again, so its stop is under way meanwhile.
    // SAFETY: the test's own agent.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    let closed = thread::scope(|scope| {
        let close = json!({"id": its["id"], "request_id": "once"});
        let closing = scope.spawn(|| app.call_timeout("close_agent", close, WAIT));
        wait(
            || "B began to stop it".into(),
            || (stops() == 1).then_some(()),
        );
        coordinator.cut();
        wait(
            || "B is not linked".into(),
            || (b.status()["state"] != "linked").then_some(()),
        );
        coordinator.restore();
        wait(
            || "B is linked again".into(),
            || (b.status()["state"] == "linked").then_some(()),
        );
        // SAFETY: the test's own agent.
        unsafe { libc::kill(pid, libc::SIGCONT) };
        closing.join().unwrap().unwrap()
    });
    assert_eq!(closed["terminated"], true, "{closed}");
    assert_eq!(stops(), 1);
}

/// A client may keep a handle longer than the connection that gave it: on the
/// next it names nobody, never the agent that has its place there.
#[test]
fn a_handle_of_an_earlier_connection_names_no_agent() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let names = Arc::new(Mutex::new(vec!["ends", "stays"]));
    let sent = Arc::new(AtomicUsize::new(0));
    let link = one.link_listing(&coordinator, {
        let (names, sent) = (names.clone(), sent.clone());
        Arc::new(move |method, _| match method {
            "list_agents" => {
                let row = |name: &&str| {
                    let key = key(name);
                    json!({"id": "its own", "process_key": key, "conversation_key": key,
                        "title": name, "pid": 7, "provider": "claude"})
                };
                let rows: Vec<_> = names.lock().unwrap().iter().map(row).collect();
                Ok(json!({"agents": rows}))
            }
            "send_message" => {
                sent.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"submitted": true}))
            }
            _ => lists("one", method),
        })
    });
    let first = connect(&socket);
    let rows = has(&first, "list_agents", "agents", &[("one", 2)]);
    let ends = rows.iter().find(|row| row["title"] == "ends").unwrap();
    *names.lock().unwrap() = vec!["stays"];
    link.wake.look();
    let next = connect(&socket);
    let rows = has(&next, "list_agents", "agents", &[("one", 1)]);
    assert_eq!(rows[0]["title"], "stays");

    let send = |id: &Value| json!({"id": id, "text": "hello"});
    let said = refused(&next, "send_message", send(&ends["id"]));
    assert!(said.contains("refresh list_agents"), "{said}");
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    next.call("send_message", send(&rows[0]["id"])).unwrap();
    assert_eq!(sent.load(Ordering::SeqCst), 1);
}

/// Keys in a made host's answers are its own.
#[test]
fn a_made_hosts_answer_names_its_own_agents_alone() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let theirs = worker_key(&one.id, &key("one-live")).unwrap();
    let answer = || -> Answer {
        let theirs = theirs.clone();
        Arc::new(move |method, _| match method {
            "agent_info" => Ok(json!({"conversation_key": theirs, "current": key("own")})),
            _ => lists("one", method),
        })
    };
    let link = one.link_listing(&coordinator, answer());
    let host = made(&coordinator, &one, &link, "guest");
    let _host = host.link_listing(&coordinator, answer());
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("guest", 1), ("one", 1)]);
    let info = |worker: &StandIn| {
        let own = worker_key(&worker.id, &key("own")).unwrap();
        let info = app.call("agent_info", json!({"conversation_key": own}));
        let info = info.unwrap();
        assert_eq!(info["current"], own, "{info}");
        info["conversation_key"].clone()
    };
    assert_eq!(info(&one), theirs);
    assert_ne!(info(&host), theirs);
}

/// The worker the rest goes to may have no harness of the others' agents: the app's
/// harnesses and logos are of every worker, whichever that is, and stay while one is off.
#[test]
fn the_app_has_every_workers_harnesses_and_logos() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let harness = |id: &str, hash: &str, launchable: bool| {
        json!({"id": id, "name": id, "capabilities": [], "launchable": launchable,
            "icon": {"glyph": "x", "fallback": "x", "color": "#000000",
                "logo": {"hash": hash.repeat(64)}}})
    };
    let having = |name: &'static str, listed: Value| -> Answer {
        Arc::new(move |method, params| match method {
            "harnesses" => Ok(listed.clone()),
            "harness_logo" => Ok(json!({"data": format!("{name}'s {}", params["id"])})),
            _ => lists(name, method),
        })
    };
    // Enrolled first, it answers the rest.
    let bare = StandIn::join(&coordinator, "bare");
    let lists_none = json!({"harnesses": [harness("program", "a", false)],
        "unfound": [{"id": "claude", "program": "claude"}, {"id": "omp", "program": "omp"}]});
    let _bare = bare.link_listing(&coordinator, having("bare", lists_none));
    let app = connect(&socket);
    let ids = || {
        let listed = app.call("harnesses", json!({})).unwrap();
        let ids = |list: &str| {
            let rows = listed[list].as_array().into_iter().flatten();
            rows.map(|row| row["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        (ids("harnesses"), ids("unfound"))
    };
    let said = |harnesses: &[&str], unfound: &[&str]| {
        let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        (owned(harnesses), owned(unfound))
    };
    wait(
        || format!("{:?}", ids()),
        || (ids() == said(&["program"], &["claude", "omp"])).then_some(()),
    );
    app.subscribe(&[Topic::Harnesses]).unwrap();
    while let Ok(Some(_)) = app.next_event(Duration::from_millis(700)) {}

    let full = StandIn::join(&coordinator, "full");
    let has = json!({"harnesses": [harness("program", "a", false), harness("claude", "c", true)]});
    let link = full.link_listing(&coordinator, having("full", has));
    let heard = app.next_event(Duration::from_secs(10)).unwrap();
    assert_eq!(heard, Some(Event::Harnesses));
    assert_eq!(app.call("teams", json!({})).unwrap()["by"], "bare");
    assert_eq!(ids(), said(&["program", "claude"], &["omp"]));
    let logo = json!({"id": "claude", "hash": "c".repeat(64), "format": "svg"});
    let read = app.call("harness_logo", logo.clone()).unwrap();
    assert_eq!(read["data"], "full's \"claude\"");

    link.close();
    wait(
        || "full is off".into(),
        || {
            let away = app.call("harness_logo", logo.clone()).err()?;
            format!("{away:#}")
                .starts_with("worker_unreachable: ")
                .then_some(())
        },
    );
    assert_eq!(ids(), said(&["program", "claude"], &["omp"]));
}

/// An agent whose harness no worker told yet is not taken for one of none: both lists say
/// that something is missing until the last linked worker told its own.
#[test]
fn harnesses_a_linked_worker_has_not_told_leave_the_lists_partial() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let one = StandIn::join(&coordinator, "one");
    let _one = one.link_listing(&coordinator, listing("one"));
    let late = StandIn::join(&coordinator, "late");
    let link = late.link_listing(
        &coordinator,
        Arc::new(|method, _| match method {
            "harnesses" => bail!("not yet"),
            _ => lists("late", method),
        }),
    );
    let app = connect(&socket);
    has(&app, "list_agents", "agents", &[("late", 1), ("one", 1)]);
    let partial = || {
        ["harnesses", "list_agents"].map(|method| {
            let listed = app.call(method, json!({})).ok();
            listed.map(|listed| listed["partial"] == true)
        })
    };
    let both = |said: bool| {
        wait(
            || format!("{:?}", partial()),
            || (partial() == [Some(said); 2]).then_some(()),
        );
    };
    both(true);
    link.close();
    let _link = late.link_listing(&coordinator, listing("late"));
    has(&app, "list_agents", "agents", &[("late", 1), ("one", 1)]);
    both(false);
}
