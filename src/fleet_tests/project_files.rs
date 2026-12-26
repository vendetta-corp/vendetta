//! Project files other workers run, as a worker lists them and passes on what
//! is asked of one: whole, each with its worker, and never another's in place
//! of the one meant.

use super::*;

/// One worker's `project_files`, each of `files` in a folder of its own.
fn listing(files: &[Value]) -> Value {
    let files: Vec<Value> = files
        .iter()
        .map(|file| {
            let mut whole = json!({"folder": "/shop", "id": "local:shop", "branch": "main",
                "project": "shop", "state": "untrusted", "trusted": false, "hash": "h",
                "agents": [], "schedules": [], "pending": []});
            let given = file.as_object().unwrap().clone();
            whole.as_object_mut().unwrap().extend(given);
            whole
        })
        .collect();
    json!({"files": files})
}

/// The files `worker`, "a", lists: the others', and its own in its test's
/// folder. An agent another test runs in this checkout has its file listed too.
fn files(worker: &Worker) -> Vec<Value> {
    let listing = worker.call("project_files", json!({}));
    let dir = worker.0.dir.canonicalize().unwrap();
    let mut files = listing["files"].as_array().unwrap().clone();
    files.retain(|file| {
        let others = file["worker"].as_str().is_some_and(|name| name != "a");
        others || std::path::Path::new(file["folder"].as_str().unwrap()).starts_with(&dir)
    });
    files
}

/// A trust dialog shows what will run, so nothing its worker says is lost on
/// the way: another worker's file differs in its worker, its agents' keys, and
/// how their places are worded alone.
#[test]
fn another_workers_file_is_listed_as_its_worker_lists_it() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let a_id = a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let key =
        |session: &str| vendetta_protocol::conversation_key("boot", "claude", 7, "11", session);
    let on_a = vendetta_protocol::worker_key(&a_id, &key("placed")).unwrap();
    let docs = json!({"id": "docs", "state": "awaiting_approval", "conversation_key": key("docs"),
        "manager": "lead", "provider": "claude", "manages": false, "place": "host"});
    let weekly = json!({"id": "weekly", "cron": "0 9 * * 1", "timezone": "UTC",
        "provider": "claude", "reuse": true, "cwd": "/shop/api"});
    let file = json!({
        "note": "NOTE",
        "agents": [
            {"id": "lead", "name": "Lead", "state": "running", "conversation_key": key("lead"),
             "provider": "claude", "model": "opus", "effort": "high", "manages": true, "place": "box"},
            {"id": "placed", "state": "paused", "reason": "why", "conversation_key": on_a,
             "manager": "lead", "provider": "claude", "manages": false, "place": "a"},
            docs,
        ],
        "schedules": [
            {"id": "nightly", "at": "2027-01-01T00:00:00Z", "agent": "lead", "provider": "claude",
             "reuse": false},
            weekly,
        ],
        "workflows": ["rules"],
        "pending": [{"kind": "agent", "id": "docs", "agent": docs},
            {"kind": "schedule", "id": "weekly", "schedule": weekly},
            {"kind": "workflow", "id": "rules"}],
    });
    let listed = listing(&[file]);
    let mut expected = listed["files"][0].clone();
    let _link = b.link(
        &coordinator,
        Arc::new(move |method, _| match method {
            "project_files" => Ok(listed.clone()),
            _ => bail!("not served: {method}"),
        }),
    );
    let on_b = |session: &str| vendetta_protocol::worker_key(&b.id, &key(session)).unwrap();
    expected["worker"] = json!("b");
    for (at, key, place) in [
        ("/agents/0", on_b("lead"), "b/box"),
        ("/agents/1", key("placed"), "host"),
        ("/agents/2", on_b("docs"), "b"),
        ("/pending/0/agent", on_b("docs"), "b"),
    ] {
        let agent = expected.pointer_mut(at).unwrap();
        agent["conversation_key"] = json!(key);
        agent["place"] = json!(place);
    }
    let seen = wait(|| "a lists b's file".into(), || files(&a).pop());
    assert_eq!(seen, expected);
}

/// Named by its folder alone, a file is the one worker's that runs it. Two
/// that do, this one among them, are told apart by their names; and one that
/// does not answer may run it, so nobody is asked in its place.
#[test]
fn a_file_named_by_its_folder_alone_is_never_taken_for_anothers() {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "250"),
    ]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let forge = Forge::new();
    let own = a.0.dir.join("own");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(
        own.join("vendetta.toml"),
        "[agents.helper]\nprovider = \"fixture\"\n",
    )
    .unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "vendetta.toml"],
        &["commit", "-q", "-m", "own"],
    ] {
        forge.git(&own, args);
    }
    let _agent = a.0.start_agent(&own, "runs");
    a.join(&coordinator, "a");
    let own = own.to_str().unwrap().to_owned();

    let asked: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let serve = |name: &str, folders: &[&str]| -> Answer {
        let files: Vec<Value> = folders.iter().map(|at| json!({"folder": at})).collect();
        let (listed, asked, name) = (listing(&files), asked.clone(), name.to_owned());
        Arc::new(move |method, params| {
            Ok(match method {
                "project_files" => listed.clone(),
                "start_declared" => {
                    asked.lock().unwrap().push((name.clone(), params));
                    json!({"folder": "", "id": "helper", "started": true})
                }
                _ => bail!("not served: {method}"),
            })
        })
    };
    let b = StandIn::join(&coordinator, "b");
    let c = StandIn::join(&coordinator, "c");
    let link_b = b.link(&coordinator, serve("b", &["/only-b", "/both", &own]));
    let link_c = c.link(&coordinator, serve("c", &["/both"]));
    // A worker is known to be away once it named its places.
    for link in [&link_b, &link_c] {
        let places = json!([{"place": "host", "os": "linux"}]);
        link.call(
            "projects_sync",
            json!({"records": [], "places": places, "trust": {}}),
        )
        .unwrap();
    }
    let start = |folder: &str| {
        a.try_owner("start_declared", json!({"folder": folder, "id": "helper"}))
            .map_err(|error| format!("{error:#}"))
    };
    let listed = wait(
        || format!("a lists its own file and theirs: {:?}", files(&a)),
        || Some(files(&a)).filter(|files| files.len() == 5),
    );
    let named: std::collections::BTreeSet<(&str, &str)> = listed
        .iter()
        .map(|file| {
            let text = |field: &str| file[field].as_str().unwrap_or("unnamed");
            (text("worker"), text("folder"))
        })
        .collect();
    assert!(named.contains(&("a", own.as_str())), "{named:?}");
    assert!(named.contains(&("b", own.as_str())), "{named:?}");

    start("/only-b").unwrap();
    let only = json!({"folder": "/only-b", "id": "helper"});
    assert_eq!(
        asked.lock().unwrap().drain(..).collect::<Vec<_>>(),
        [("b".to_owned(), only)]
    );
    for (folder, both) in [("/both", "b and c"), (own.as_str(), "a and b")] {
        let refused = start(folder).unwrap_err();
        let told = format!("ambiguous: {both} each run a vendetta.toml in {folder}");
        assert!(refused.starts_with(&told), "{refused}");
    }
    // Its own, by its name; and a folder nobody runs a file in is asked here.
    let here = json!({"at": "a", "folder": own, "id": "nobody"});
    let refused = format!("{:#}", a.try_owner("start_declared", here).unwrap_err());
    assert!(refused.contains("declares no agent nobody"), "{refused}");
    let nowhere = start("/nowhere").unwrap_err();
    assert!(nowhere.contains("/nowhere is not a folder"), "{nowhere}");

    // One is away, and may run a file in any of them.
    drop(link_c);
    let silent = |who: &str, folder: &str| {
        let refused = start(folder).unwrap_err();
        let told = format!("worker_unreachable: {who} did not answer");
        refused.starts_with(&told).then_some(()).ok_or(refused)
    };
    wait(
        || format!("c is away: {:?}", silent("c", "/nowhere")),
        || silent("c", "/nowhere").ok(),
    );
    assert_eq!(silent("c", "/only-b"), Ok(()));
    coordinator.cut();
    wait(
        || format!("both are away: {:?}", silent("b and c", "/nowhere")),
        || silent("b and c", "/nowhere").ok(),
    );
    assert!(
        asked.lock().unwrap().is_empty(),
        "one was asked in place of the other"
    );
}

/// What the owner lets this worker's agents do in their place holds once the
/// worker has a coordinator, of its own files; the rest stays the owner's.
#[test]
fn an_agent_let_trust_a_project_does_so_beside_a_coordinator() {
    timers(&[("PROJECT_READ", "250")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "[owner]\nagents_may = [\"trust_project\"]\n");
    let shop = a.0.dir.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(
        shop.join("vendetta.toml"),
        "[agents.helper]\nprovider = \"fixture\"\n",
    )
    .unwrap();
    let forge = Forge::new();
    for args in [
        &["init", "-q"][..],
        &["add", "vendetta.toml"],
        &["commit", "-q", "-m", "shop"],
    ] {
        forge.git(&shop, args);
    }
    let agent = a.0.start_agent(&shop, "agent");
    a.join(&coordinator, "a");
    a.owner(
        "owner_agents_confirm",
        json!({"agents_may": ["trust_project"]}),
    );
    let file = wait(
        || format!("a lists its file: {:?}", files(&a)),
        || files(&a).pop().filter(|file| file["worker"] == "a"),
    );
    let trust = json!({"folder": shop, "trusted": true, "hash": file["hash"]});
    a.0.as_agent(&agent, "trust_project", trust).unwrap();
    wait(
        || format!("a runs its file: {:?}", files(&a)),
        || (files(&a)[0]["trusted"] == true).then_some(()),
    );
    let start = json!({"folder": shop, "id": "helper"});
    let refused = a.0.as_agent(&agent, "start_declared", start).unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
}

/// The dashboard waits 30 s for its overview, and a worker that hangs may
/// take a listing's whole time: its board and its files are asked at once.
#[test]
fn the_overview_asks_of_boards_and_files_at_once() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    // Each answers once the other is asked too.
    let asked = Arc::new((
        Mutex::new(std::collections::BTreeSet::new()),
        Condvar::new(),
    ));
    let _link = b.link(
        &coordinator,
        Arc::new(move |method, _| {
            let answer = match method {
                "overview" => json!({"ready": [{"id": "theirs", "title": "THEIRS"}]}),
                "project_files" => listing(&[json!({"folder": "/theirs"})]),
                _ => bail!("not served: {method}"),
            };
            let (methods, told) = &*asked;
            let mut methods = methods.lock().unwrap();
            methods.insert(method.to_owned());
            told.notify_all();
            let (_methods, late) = told
                .wait_timeout_while(methods, WAIT, |methods| methods.len() < 2)
                .unwrap();
            anyhow::ensure!(!late.timed_out(), "{method} alone was asked");
            Ok(answer)
        }),
    );
    let board = a.call("overview", json!({}));
    assert_eq!(board["ready"][0]["title"], "THEIRS", "{board}");
    let files = board["project_files"].as_array().unwrap();
    let theirs = files.iter().find(|file| file["folder"] == "/theirs");
    assert_eq!(theirs.expect("b's file")["worker"], "b", "{board}");
}

/// The files of a worker that leaves go from the others' lists as it does,
/// by the event that has them read again.
#[test]
fn a_worker_that_leaves_tells_the_others_to_read_the_files_again() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = StandIn::join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let link_a = a.link(&coordinator, refuse_all());
    let told = |what: &str| {
        wait(
            || format!("{what}: {:?}", link_a.events.lock().unwrap()),
            || {
                let mut events = link_a.events.lock().unwrap();
                let at = events
                    .iter()
                    .position(|event| *event == vendetta_protocol::Event::ProjectFiles)?;
                events.drain(..=at);
                Some(())
            },
        );
    };
    let link_b = b.link(&coordinator, refuse_all());
    told("b joined");
    drop(link_b);
    told("b left");
}
