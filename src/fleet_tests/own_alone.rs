//! What a worker's own app is answered with, beside another caller there: that
//! worker's own agents, projects, places, timers, alerts and approvals alone, and
//! a start or a call elsewhere refused, never answered as gone. The coordinator's
//! app and every other caller go on seeing all.

use super::app_delete::connect;
use super::schedules::schedule;
use super::served::bridge;
use super::*;
use vendetta_protocol::{conversation_key, worker_key};

const HERE: &str = "git:git.example.dev/team/here";
const THERE: &str = "git:git.example.dev/team/there";

fn ids(listed: &Value, list: &str, field: &str) -> Vec<String> {
    let entries = listed[list].as_array().unwrap().iter();
    let mut ids: Vec<String> = entries
        .map(|entry| {
            entry
                .pointer(field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    ids.sort();
    ids
}

#[test]
fn a_workers_own_app_is_answered_with_its_own_alone() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
    ]);
    let forge = Forge::new();
    let urls =
        ["here", "there"].map(|name| forge.repo(&format!("team/{name}"), &[("README", "x\n")]));
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let coordinator = Coordinator::start("");
    let a = Worker::with_tmux("a", Some(&forge), |_| toml);
    let b = Worker::with_tmux("b", Some(&forge), |_| String::new());
    // The first is the Master's, where a timer that names no place runs.
    let b_id = b.join(&coordinator, "b");
    let a_id = a.join(&coordinator, "a");
    for (worker, url, name) in [(&a, &urls[0], "here"), (&b, &urls[1], "there")] {
        let checkout = worker.0.dir.join(name);
        forge.clone(url, &checkout);
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
    }
    let timer = |id: &str, place| a.call("create_schedule", schedule(id, 600, Some(place)).1);
    timer("on-a", "host");
    timer("on-b", "b");
    b.0.run(|| ());
    b.call("alert", json!({"text": "From b"}));

    // Another caller on A sees both workers'.
    let agents = |listed: &Value| ids(listed, "agents", "/cwd");
    wait(
        || format!("A lists both agents: {}", a.call("list_agents", json!({}))),
        || (agents(&a.call("list_agents", json!({}))).len() == 2).then_some(()),
    );
    let projects = |listed: &Value| ids(listed, "projects", "/id");
    wait(
        || "A lists both projects".into(),
        || {
            let listed = projects(&a.call("list_projects", json!({})));
            [HERE, THERE]
                .iter()
                .all(|id| listed.iter().any(|one| one == id))
                .then_some(())
        },
    );
    wait(
        || "both timers have their worker".into(),
        || {
            let listed = a.call("list_schedules", json!({}));
            let records = listed["schedules"].as_array()?.clone();
            (records.len() == 2 && records.iter().all(|one| one["target"].is_object()))
                .then_some(())
        },
    );
    wait(
        || "A lists B's alert".into(),
        || (a.call("alerts", json!({}))["alerts"].as_array()?.len() == 1).then_some(()),
    );
    let options = a.call("launch_options", json!({}));
    let places = &options["places"];
    assert!(places.as_array().unwrap().contains(&json!("b")), "{places}");
    // What each computer's agents start with is its own to say.
    let defaults = &options["defaults"];
    for place in ["host", "b"] {
        assert_eq!(defaults[place]["fixture"][0], json!({}), "{defaults}");
    }

    // A's own app is answered with A's alone.
    let app = connect(&socket);
    let call = |method: &str, args: Value| app.call(method, args).unwrap();
    let own = agents(&call("list_agents", json!({})));
    assert_eq!(own.len(), 1, "{own:?}");
    assert!(own[0].ends_with("/here"), "{own:?}");
    let listed = call("list_projects", json!({}));
    let shown = projects(&listed);
    assert!(shown.iter().any(|id| id == HERE), "{listed}");
    assert!(!shown.iter().any(|id| id == THERE), "{listed}");
    for project in listed["projects"].as_array().unwrap() {
        let places = ids(project, "places", "/place");
        assert!(!places.contains(&"b".to_owned()), "{project}");
        assert_eq!(project["default_place"], "host", "{project}");
    }
    for (method, id) in [
        ("list_schedules", "/schedule/id"),
        ("scheduler_status", "/schedule/id"),
    ] {
        let listed = call(method, json!({}));
        assert_eq!(ids(&listed, "schedules", id), ["on-a"], "{listed}");
    }
    assert_eq!(call("alerts", json!({}))["alerts"], json!([]));
    let places = &call("launch_options", json!({}))["places"];
    assert!(places.is_null(), "{places}");

    // B's agent asks for something: a card on A, but not for A's own app.
    let asks = b.0.start_agent(&b.0.dir, "asks");
    let _ =
        b.0.as_agent(&asks, "secret_ask", json!({"label": "Code", "wait_ms": 0}));
    let cards = |listed: Value| ids(&listed, "requests", "/id");
    let card = wait(
        || "A's owner sees B's card".into(),
        || cards(a.owner("secret_requests", json!({}))).pop(),
    );

    // B's agent is unknown to it, not gone; and nothing starts on B.
    let inner = conversation_key("boot", "fixture", 7, "11", "session");
    let theirs = worker_key(&b_id, &inner).unwrap();
    for (method, args) in [
        ("send_message", json!({"id": theirs, "text": "hello"})),
        ("list_history", json!({"conversation_keys": [theirs]})),
        (
            "create_agent",
            json!({"provider": "fixture", "project_id": HERE, "place": "b"}),
        ),
        ("create_schedule", schedule("more", 600, Some("b")).1),
        (
            "secret_decide",
            json!({"request": card, "allow": false, "also": []}),
        ),
    ] {
        let refused = format!("{:#}", app.call(method, args).unwrap_err());
        assert!(
            refused.contains(crate::worker::fleet::OWN_ALONE),
            "{method}: {refused}"
        );
    }

    // Auto is this computer there, whoever's turn it is.
    for _ in 0..2 {
        let args =
            json!({"provider": "fixture", "project_id": HERE, "place": "auto", "check_only": true});
        let checked = call("create_agent", args);
        assert_eq!(checked["place"], "host", "{checked}");
        assert!(checked["refused"].is_null(), "{checked}");
    }

    // A timer of a project whose place it does not name runs here, so it shows here.
    call("create_schedule", schedule("unplaced", 600, None).1);
    wait(
        || {
            format!(
                "the app lists its timer: {}",
                call("list_schedules", json!({}))
            )
        },
        || {
            let listed = call("list_schedules", json!({}));
            let mut records = listed["schedules"].as_array()?.iter();
            let unplaced = records.find(|one| one["schedule"]["id"] == "unplaced")?;
            (unplaced["target"]["worker"] == a_id.as_str()).then_some(())
        },
    );
    // Another caller still sees every one.
    assert_eq!(agents(&a.call("list_agents", json!({}))).len(), 3);
}

/// Its app shows no manager on another computer, so what it sends as an
/// agent's managers, or takes it out of every team, says nothing of one.
#[test]
fn a_manager_on_another_computer_stays_when_a_workers_own_app_changes_the_others() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let a = Worker::start("a", &toml);
    let [member, here] = ["member", "here"].map(|name| a.0.start_agent(&a.0.dir, name));
    let (member, here) = (member.key(), here.key());
    wait(
        || "both are listed".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            (ids(&listed, "agents", "/conversation_key").len() == 2).then_some(())
        },
    );
    let theirs = conversation_key("boot", "fixture", 7, "11", "session");
    let there = worker_key("90f3161ee73892d5", &theirs).unwrap();
    let teams = || vendetta_agents::agents::teams::current();
    let managers = || {
        a.0.run(|| {
            let teams = teams();
            let mut managers = teams.managers_of(&member);
            managers.sort_unstable();
            managers.into_iter().map(str::to_owned).collect::<Vec<_>>()
        })
    };
    a.0.run(|| {
        vendetta_agents::agents::teams::update(|teams| {
            teams.assign(&there, std::slice::from_ref(&member))
        })
    })
    .unwrap();
    let mut both = vec![here.clone(), there.clone()];
    both.sort_unstable();

    let app = connect(&socket);
    let set = |managers: &[&String]| {
        let args = json!({"agent": member, "managers": managers});
        app.call("set_managers", args).unwrap()
    };
    let added = set(&[&here]);
    assert_eq!(added["added"], json!([here]), "{added}");
    assert_eq!(added["removed"], json!([]), "{added}");
    assert_eq!(managers(), both);
    let removed = set(&[]);
    assert_eq!(removed["removed"], json!([here]), "{removed}");
    assert_eq!(managers(), std::slice::from_ref(&there));

    // Out of every team it shows; then, as it shows none, nothing more.
    set(&[&here]);
    let release = || app.call("release_agents", json!({"agents": [member]}));
    assert_eq!(release().unwrap()["released"], json!([member]));
    assert_eq!(managers(), std::slice::from_ref(&there));
    assert_eq!(release().unwrap()["released"], json!([]));
    assert_eq!(managers(), [there]);

    // Another caller, who sees both, sets exactly those it names.
    a.owner("set_managers", json!({"agent": member, "managers": []}));
    assert!(managers().is_empty());
}

/// Where an agent can start is known from what each worker synced.
#[test]
fn the_places_a_launch_names_ask_no_worker() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let asked = Arc::new(AtomicUsize::new(0));
    let counts = asked.clone();
    let _link = b.link(
        &coordinator,
        Arc::new(move |method, _| {
            if method == "list_sandboxes" {
                counts.fetch_add(1, Ordering::SeqCst);
            }
            Ok(json!({"agents": []}))
        }),
    );
    wait(
        || "A sees B linked".into(),
        || {
            let known = a.call("list_workers", json!({}));
            let mut known = known["workers"].as_array()?.iter();
            known
                .any(|one| one["id"] == b.id.as_str() && one["state"] == "linked")
                .then_some(())
        },
    );
    // B is one as soon as it is linked: it has synced nothing yet.
    let places = a.call("launch_options", json!({}))["places"].clone();
    assert!(places.as_array().unwrap().contains(&json!("b")), "{places}");
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    // The sandboxes name each worker that answered, one with none too.
    let listed = a.call("list_sandboxes", json!({}));
    assert_eq!(listed["answered"], json!([{"id": b.id, "name": "b"}]));
}
