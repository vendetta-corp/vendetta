//! Every call the table says is an agent's (`vendetta_protocol::reach`), made
//! on one worker about another's agent: it runs on that worker, by its own
//! names, and only for whom the table lets ask. While its worker is out of
//! reach that is the reason given, and a call that is this worker's alone
//! says so.

use super::*;
use vendetta_protocol::reach::{Asker, at_a_worker, of_agents};

/// A stand-in's answer that lists one agent and notes every other call.
struct Remote {
    process: String,
    conversation: String,
    heard: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Remote {
    fn new(pid: u32) -> Self {
        let start = "11";
        Self {
            process: vendetta_protocol::process_key("boot", "claude", pid, start),
            conversation: vendetta_protocol::conversation_key(
                "boot", "claude", pid, start, "session",
            ),
            heard: Arc::default(),
        }
    }

    fn answer(&self) -> Answer {
        let (process, conversation) = (self.process.clone(), self.conversation.clone());
        let heard = self.heard.clone();
        Arc::new(move |method, params| {
            Ok(match method {
                "list_agents" => json!({"agents": [{
                    "id": "theirs", "process_key": process, "conversation_key": conversation,
                    "provider": "claude", "project": "p", "cwd": "/p", "state": "idle",
                    "pid": 7, "pane": "", "sessions": []
                }]}),
                "list_history" => json!({"entries": [{
                    "id": "theirs", "process_key": process, "conversation_key": conversation,
                    "provider": "claude", "project": "p", "cwd": "/p", "title": "t",
                    "exited": false, "updated_ms": 1
                }]}),
                "agent_notes" => json!({"notes": []}),
                "list_projects" => json!({"projects": []}),
                _ => {
                    let agents = params["agents"].clone();
                    let mut answer = json!({"id": "theirs", "agents": agents});
                    if method == "adopt_declared" {
                        answer["conversation_key"] = params["agent"].clone();
                    }
                    heard.lock().unwrap().push((method.to_owned(), params));
                    answer
                }
            })
        })
    }

    fn last(&self) -> Option<(String, Value)> {
        self.heard.lock().unwrap().last().cloned()
    }
}

/// `method`'s arguments with `key` in each of `names`, and what it needs beside.
pub(super) fn naming(method: &str, names: &[&str], key: &str) -> Value {
    let mut args = match method {
        // Checked whole before it is routed.
        "send_image" => json!({"text": "", "images": [{"mime_type": "image/png",
            "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="}]}),
        _ => json!({}),
    };
    for name in names {
        args[*name] = if *name == "agents" {
            json!([key])
        } else {
            json!(key)
        };
    }
    args
}

#[test]
fn every_call_about_another_workers_agent_runs_on_its_worker() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let remote = Remote::new(7);
    let linked = other.link(&coordinator, remote.answer());
    let wrapped = vendetta_protocol::worker_key(&other.id, &remote.conversation).unwrap();
    wait(
        || "A lists the other worker's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == wrapped.as_str())
                .then_some(())
        },
    );
    let caller = a.0.start_agent(&a.0.dir, "a-caller");

    for (method, names, asker) in of_agents() {
        // A handle, where it takes one: the caller resolves the key to it.
        let names = if names.contains(&"id") {
            &["id"]
        } else {
            names
        };
        let args = naming(method, names, &wrapped);
        let before = remote.heard.lock().unwrap().len();
        if asker != Asker::Anyone {
            let refused =
                a.0.as_agent(&caller, method, args.clone())
                    .expect_err(method);
            assert!(
                refused.to_string().contains("owner_only"),
                "{method}: {refused:#}"
            );
            assert_eq!(
                remote.heard.lock().unwrap().len(),
                before,
                "{method} was asked for an agent"
            );
        }
        a.owner(method, args);
        let (heard, params) = remote.last().unwrap();
        assert_eq!(heard, method);
        assert_eq!(remote.heard.lock().unwrap().len(), before + 1, "{method}");
        // By its own names, never the wrapped ones.
        let own = naming(method, names, &remote.conversation);
        for name in names {
            let expected = match *name {
                "id" => json!("theirs"),
                name => own[name].clone(),
            };
            assert_eq!(params[*name], expected, "{method}: {params}");
        }
    }

    // This worker's alone: refused with why, never answered as unknown.
    let error = a
        .try_owner("focus_agent", json!({"process_key": wrapped}))
        .unwrap_err();
    assert!(
        error.to_string().contains("worker_unsupported: focus_agent is for this worker's own agents: it acts on this machine's own terminals"),
        "{error:#}"
    );

    // Its worker dropped off: the coordinator says so, by its name. A call
    // caught as the link goes is told how that link ended.
    drop(linked);
    wait(
        || "the coordinator drops the other worker".into(),
        || {
            let choice = json!({"conversation_key": wrapped, "model": "opus"});
            let error = a.try_owner("set_agent_choice", choice).err()?;
            let error = format!("{error:#}");
            assert!(!error.contains(&other.id), "{error}");
            assert!(
                error.starts_with("worker_unreachable: ")
                    || error.starts_with("worker_uncertain: "),
                "{error}"
            );
            error
                .contains("worker_unreachable: other is not linked to the coordinator now")
                .then_some(())
        },
    );

    // This worker's own link down: that is the reason, whatever the call.
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    for (method, names, _) in of_agents().filter(|(method, ..)| *method != "send_image") {
        let names = if names.contains(&"id") {
            &["conversation_key"]
        } else {
            names
        };
        let error = a
            .try_owner(method, naming(method, names, &wrapped))
            .expect_err(method);
        assert!(
            error.to_string().contains("worker_unreachable: "),
            "{method}: {error:#}"
        );
    }
}

/// A worker from before `for_agent` refuses an agent's call that says it.
#[test]
fn a_worker_that_does_not_know_who_asks_needs_the_update() {
    let coordinator = Coordinator::start("");
    let may = json!({"agents_may": ["trust_project"]});
    let a = Worker::start("a", "[owner]\nagents_may = [\"trust_project\"]\n");
    a.owner("owner_agents_confirm", may);
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let remote = Remote::new(7);
    let answer = remote.answer();
    let _linked = other.link(
        &coordinator,
        Arc::new(move |method, params| {
            if params["for_agent"] == true {
                bail!("unknown field `for_agent`, expected `id`");
            }
            answer(method, params)
        }),
    );
    let wrapped = vendetta_protocol::worker_key(&other.id, &remote.conversation).unwrap();
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    wait(
        || "A lists the other worker's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == wrapped.as_str())
                .then_some(())
        },
    );
    let trust = json!({"at": "other", "folder": "/p", "trusted": true, "hash": "h"});
    let refused =
        a.0.as_agent(&caller, "trust_project", trust.clone())
            .unwrap_err();
    assert_eq!(
        format!("{refused:#}"),
        "worker_unsupported: that computer needs the update"
    );
    a.owner("trust_project", trust);
    // A restart says it too, as the Master's is the owner's alone.
    let restart = json!({"id": wrapped});
    let refused =
        a.0.as_agent(&caller, "restart_agent", restart.clone())
            .unwrap_err();
    assert_eq!(
        format!("{refused:#}"),
        "worker_unsupported: that computer needs the update"
    );
    let owners = a.try_owner("restart_agent", restart);
    assert!(!format!("{owners:?}").contains("needs the update"));
}

/// Of another worker's jobs an agent reads those a launch starts there, which
/// it follows; the owner reads them all.
#[test]
fn an_agent_reads_only_the_launches_among_another_workers_jobs() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let jobs = [
        ("people_add", Some("ana")),
        ("host_create", None),
        ("project_create", None),
        ("project_create", Some("ana")),
        ("project_clone", None),
        ("host_destroy", None),
    ];
    let all = jobs.map(|(kind, person)| (kind.to_owned(), person.map(str::to_owned)));
    let _linked = other.link(
        &coordinator,
        Arc::new(move |method, _| match method {
            "jobs" => {
                let listed = jobs.map(|(kind, person)| json!({"kind": kind, "person": person}));
                Ok(json!({ "jobs": listed }))
            }
            _ => bail!("The stand-in serves no {method}"),
        }),
    );
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let read = |jobs: Value| -> Vec<(String, Option<String>)> {
        let jobs = jobs["jobs"].as_array().unwrap().iter();
        jobs.map(|job| serde_json::from_value(json!([job["kind"], job["person"]])).unwrap())
            .collect()
    };
    let at = json!({"at": "other"});
    assert_eq!(read(a.owner("jobs", at.clone())), all);
    let followed = read(a.0.as_agent(&caller, "jobs", at).unwrap());
    let launched = ["host_create", "project_create", "project_clone"];
    assert_eq!(followed, launched.map(|kind| (kind.to_owned(), None)));
}

/// One worker refuses, one does it, and the link of the third ends before its
/// answer: each is told, and what is unknown first, never lost in the refusal.
#[test]
fn a_call_to_several_workers_tells_what_each_did() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let (does, cut) = (
        StandIn::join(&coordinator, "does"),
        StandIn::join(&coordinator, "cut"),
    );
    let (remote, reached, gone) = (
        Remote::new(7),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let _linked = does.link(&coordinator, remote.answer());
    let ends = cut.link(&coordinator, {
        let (reached, gone) = (reached.clone(), gone.clone());
        Arc::new(move |method, _| {
            if method == "keep_agents" {
                reached.store(true, Ordering::Release);
                while !gone.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            bail!("The stand-in serves no {method}")
        })
    });
    let wrapped =
        |worker: &StandIn| vendetta_protocol::worker_key(&worker.id, &remote.conversation).unwrap();
    let unknown_here = vendetta_protocol::conversation_key("boot", "claude", 9, "12", "gone");
    let keep = |agents: Value| {
        a.try_owner("keep_agents", json!({"agents": agents, "kept": true}))
            .map_err(|error| format!("{error:#}"))
    };
    wait(
        || "A knows both workers' names".into(),
        || {
            let listed = a.owner("list_workers", json!({}));
            let linked = |name: &str| {
                let of = |worker: &&Value| worker["name"] == name && worker["state"] == "linked";
                listed["workers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|worker| of(&worker))
            };
            (linked("does") && linked("cut")).then_some(())
        },
    );

    // A refusal and a change: both, and nothing unknown.
    let said = keep(json!([unknown_here, wrapped(&does)])).unwrap_err();
    assert!(said.starts_with("Refused on a: "), "{said}");
    assert!(said.ends_with(". Changed on does"), "{said}");

    let said = thread::scope(|scope| {
        let asked =
            scope.spawn(|| keep(json!([unknown_here, wrapped(&does), wrapped(&cut)])).unwrap_err());
        wait(
            || "the call reaches the worker whose link ends".into(),
            || reached.load(Ordering::Acquire).then_some(()),
        );
        ends.close();
        gone.store(true, Ordering::Release);
        asked.join().unwrap()
    });
    assert!(
        said.starts_with("worker_uncertain: Unknown on cut: "),
        "{said}"
    );
    assert!(said.contains(". Refused on a: "), "{said}");
    assert!(said.ends_with(". Changed on does"), "{said}");
    assert_eq!(remote.heard.lock().unwrap().len(), 2);

    // Its link down before the call is sent, nothing is unknown.
    let said = wait(
        || "the coordinator drops the worker".into(),
        || {
            let said = keep(json!([wrapped(&does), wrapped(&cut)])).err()?;
            said.contains("worker_unreachable").then_some(said)
        },
    );
    assert!(said.starts_with("Refused on cut: "), "{said}");
    assert!(said.ends_with(". Changed on does"), "{said}");
}

#[test]
fn every_call_that_names_a_worker_runs_on_it() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let remote = Remote::new(7);
    let linked = other.link(&coordinator, remote.answer());
    wait(
        || "A reaches the other worker by its name".into(),
        || a.try_owner("jobs", json!({"at": "other"})).ok(),
    );
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let wrapped = vendetta_protocol::worker_key(&other.id, &remote.conversation).unwrap();
    for method in at_a_worker() {
        let mut args = json!({"at": "other", "name": "box"});
        let mut told = json!({"name": "box"});
        // It names an agent too, as this worker lists it and as its own does.
        if method == "adopt_declared" {
            args["agent"] = json!(wrapped);
            told["agent"] = json!(remote.conversation);
        }
        // An agent reads a worker's jobs as it does its own worker's.
        if method == "jobs" {
            a.0.as_agent(&caller, method, args.clone()).unwrap();
            assert_eq!(remote.last().unwrap(), (method.to_owned(), told.clone()));
        }
        let before = remote.heard.lock().unwrap().len();
        if method != "jobs" {
            let refused =
                a.0.as_agent(&caller, method, args.clone())
                    .expect_err(method);
            assert!(
                refused.to_string().contains("owner_only"),
                "{method}: {refused:#}"
            );
        }
        assert_eq!(
            remote.heard.lock().unwrap().len(),
            before,
            "{method} was asked for an agent"
        );
        let answer = a.owner(method, args);
        // The agent it bound is named as this worker lists it.
        if method == "adopt_declared" {
            assert_eq!(answer["conversation_key"], wrapped.as_str(), "{answer}");
        }
        // Once, and as its own: no worker is named to it.
        assert_eq!(remote.heard.lock().unwrap().len(), before + 1, "{method}");
        assert_eq!(remote.last().unwrap(), (method.to_owned(), told));
    }
    let own = json!({"at": "other", "name": "box", "agent": caller.key()});
    let refused_own = format!("{:#}", a.try_owner("adopt_declared", own).unwrap_err());
    assert!(
        refused_own.contains("binds only an agent it runs"),
        "{refused_own}"
    );
    let refused = |args: Value| format!("{:#}", a.try_owner("sandbox_start", args).unwrap_err());
    let both = refused(json!({"at": "other", "person": "ana", "name": "box"}));
    assert!(both.contains("takes a person or a worker"), "{both}");
    let unknown = refused(json!({"at": "nobody", "name": "box"}));
    assert!(
        unknown.contains("worker_unreachable: no worker nobody is linked"),
        "{unknown}"
    );
    // Its own name is this worker.
    let before = remote.heard.lock().unwrap().len();
    assert_eq!(a.owner("jobs", json!({"at": "a"})), json!({"jobs": []}));
    assert_eq!(remote.heard.lock().unwrap().len(), before);

    // Its own link gives the call no channel, as while the coordinator is frozen.
    a.0.instance.set_var("VENDETTA_TEST_LINK_HELLO_MS", "1000");
    coordinator.hold(true);
    let silent = refused(json!({"at": "other", "name": "box"}));
    assert!(silent.starts_with("coordinator_unreachable: "), "{silent}");
    drop(linked);
    coordinator.hold(false);
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    let unlinked = refused(json!({"at": "other", "name": "box"}));
    assert!(unlinked.contains("coordinator_unreachable: "), "{unlinked}");
}

#[test]
fn a_call_naming_agents_of_several_workers_runs_on_each() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let started = |worker: &Worker, name: &str| {
        let project = worker.0.dir.join(name);
        std::fs::create_dir_all(project.join(".git")).unwrap();
        worker.0.start_agent(&project, name)
    };
    let (own, theirs) = (started(&a, "own"), started(&b, "theirs"));
    a.0.status(&own, json!({"state": "idle"}));
    b.0.status(&theirs, json!({"state": "idle"}));
    let kept = |worker: &Worker, on: Option<&str>| {
        worker.call("list_agents", json!({}))["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["worker"]["id"].as_str() == on && agent["session_id"] != "")
            .map(|agent| {
                let key = agent["conversation_key"].as_str().unwrap().to_owned();
                (key, agent["kept"] == true)
            })
    };
    let (mine, wrapped) = wait(
        || "A lists its own agent and B's".into(),
        || Some((kept(&a, None)?.0, kept(&a, Some(&b_id))?.0)),
    );
    // Deleted as an exited conversation, one that runs is left as it is.
    let refused = a.owner("delete_agent", json!({"agent": wrapped, "exited": true}));
    assert_eq!(refused["rejected"], true, "{refused}");
    assert_eq!(refused["reason"], "It runs again", "{refused}");
    let done = a.owner(
        "keep_agents",
        json!({"agents": [mine, wrapped], "kept": true}),
    );
    assert_eq!(done, json!({"agents": [mine, wrapped], "kept": true}));
    // B keeps it, and A shows so.
    assert!(kept(&b, None).unwrap().1);
    wait(
        || "A shows both kept".into(),
        || (kept(&a, None)?.1 && kept(&a, Some(&b_id))?.1).then_some(()),
    );
}

/// A handle names an agent on the connection that listed it: another, which
/// lists the same agent, refuses it and knows it by its own.
#[test]
fn a_handle_from_another_connection_is_refused() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let project = b.0.dir.join("theirs");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let _agent = b.0.start_agent(&project, "theirs");
    let handle = |listing: Value| {
        listing["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["worker"]["id"] == *b_id && agent["session_id"] != "")
            .map(|agent| agent["id"].clone())
    };
    let first = wait(
        || "A lists B's agent".into(),
        || handle(a.call("list_agents", json!({}))),
    );
    let other = a.0.subscribed(&[vendetta_protocol::Topic::Alerts]);
    let second = wait(
        || "another connection lists it".into(),
        || handle(other.call("list_agents", json!({})).unwrap()),
    );
    assert_ne!(first, second);
    let send = |id: &Value| {
        let message = json!({"id": id, "text": "hello"});
        other.call("send_message", message).unwrap()
    };
    let refused = send(&first);
    assert_eq!(refused["submitted"], false, "{refused}");
    assert_eq!(refused["rejected"], true, "{refused}");
    assert_eq!(refused["reason"], "unavailable", "{refused}");
    let sent = send(&second);
    assert_eq!(sent["submitted"], true, "{sent}");
}

/// Each kind of call the coordinator passes on to worker `id`, named `name` and
/// the Master's: the link's method, and what it is asked.
fn passed_on(name: &str, id: &str) -> Vec<(&'static str, Value)> {
    let key = contained::key(id, "theirs");
    let request = vendetta_protocol::worker_prompt(id, "r-0011223344556677");
    vec![
        (
            "fleet_call",
            json!({"worker": name, "method": "sandbox_stop", "params": {"name": "box"}}),
        ),
        (
            "fleet_call",
            json!({"key": key, "history": false, "method": "keep_agents",
                "params": {"agents": [key], "kept": true}}),
        ),
        (
            "fleet_call",
            json!({"worker": id, "method": "secret_decide",
                "params": {"request": request, "allow": false, "passed": {}}}),
        ),
        (
            "fleet_call",
            json!({"worker": name, "method": "create_agent", "params": {"provider": "fixture"}}),
        ),
        (
            "fleet_call",
            json!({"worker": id, "method": "run_schedule", "params": {"id": "review"}}),
        ),
        (
            "fleet_call",
            json!({"master": true, "method": "start_master", "params": {}}),
        ),
    ]
}

/// A worker's link ends with a call on its way there: it may have run, whichever
/// call it is.
#[test]
fn a_call_passed_on_and_cut_off_may_have_run() {
    let coordinator = Coordinator::start("");
    // First enrolled, so the Master's.
    let other = StandIn::join(&coordinator, "other");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    // The method the worker had when its link ended, and what the asker was told.
    let cut = |call: &str, params: Value| {
        let (hears, reached) = std::sync::mpsc::channel();
        let gone = Arc::new(AtomicBool::new(false));
        let ended = gone.clone();
        // Its agents untold: what it hears is the coordinator's asking alone.
        let link = other.link_telling(
            &coordinator,
            Arc::new(move |method, _| {
                let _ = hears.send(method.to_owned());
                while !ended.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(json!({}))
            }),
            false,
        );
        thread::scope(|scope| {
            let asked = scope.spawn(|| asks.call(call, params));
            let method = reached.recv_timeout(WAIT).unwrap();
            link.close();
            gone.store(true, Ordering::Release);
            (method, format!("{:#}", asked.join().unwrap().unwrap_err()))
        })
    };
    for (call, params) in passed_on("other", &other.id) {
        let asked = params["method"].as_str().unwrap().to_owned();
        let (method, said) = cut(call, params);
        assert_eq!(method, asked);
        assert!(said.starts_with("worker_uncertain: "), "{method}: {said}");
        assert!(said.ends_with("; it may have run"), "{method}: {said}");
    }
}

/// The coordinator stops waiting for a worker that has the call and never answers,
/// for a page or its state, which someone waits for, much sooner.
#[test]
fn a_call_its_worker_never_answers_may_have_run() {
    timers(&[("FLEET_HOST", "1500"), ("FLEET_PAGE", "100")]);
    let coordinator = Coordinator::start("");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    let other = StandIn::join(&coordinator, "other");
    let gone = Arc::new(AtomicBool::new(false));
    let ended = gone.clone();
    let _link = other.link(
        &coordinator,
        Arc::new(move |_, _| {
            while !ended.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({}))
        }),
    );
    let mut waited = Vec::new();
    for (method, params) in [
        ("page_state", json!({"page": "plan"})),
        ("read_page", json!({"page": "plan"})),
        ("save_page_state", json!({"page": "plan", "state": 1})),
        ("sandbox_stop", json!({"name": "box"})),
    ] {
        let call = json!({"worker": "other", "method": method, "params": params});
        let began = Instant::now();
        let said = format!("{:#}", asks.call("fleet_call", call).unwrap_err());
        waited.push(began.elapsed());
        assert!(said.starts_with("worker_uncertain: "), "{said}");
        assert!(said.contains("did not answer in time"), "{said}");
    }
    gone.store(true, Ordering::Release);
    let soon = |waited: &Duration| *waited < Duration::from_millis(1500);
    assert!(waited[..3].iter().all(soon), "{waited:?}");
}

/// A linked worker that opens no channel, as a frozen one, was sent nothing.
/// The listing that leaves it out says why, and not that the coordinator did.
#[test]
fn a_call_to_a_worker_that_answers_no_hello_was_not_sent() {
    timers(&[("LINK_HELLO", "1000")]);
    let coordinator = Coordinator::start("");
    let b = Worker::start("b", "");
    let b_id = b.join(&coordinator, "b");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    coordinator.hold(true);
    let (listed, said) = thread::scope(|scope| {
        let listed = json!({"method": "list_sandboxes", "params": {}});
        let listed = scope.spawn(|| asks.call("fleet_list", listed).unwrap());
        let final_text = (
            "fleet_call",
            json!({"worker": b_id, "method": "read_final", "params": {}}),
        );
        let calls: Vec<_> = (passed_on("b", &b_id).into_iter())
            .chain([final_text])
            .map(|(call, params)| {
                let asks = &asks;
                scope.spawn(move || {
                    let refused = asks.call(call, params.clone()).unwrap_err();
                    (format!("{call} {params}"), format!("{refused:#}"))
                })
            })
            .collect();
        let said: Vec<(String, String)> = (calls.into_iter())
            .map(|call| call.join().unwrap())
            .collect();
        (listed.join().unwrap(), said)
    });
    coordinator.hold(false);
    let listed = &listed["workers"][0];
    assert_eq!(listed["name"], "b");
    assert_eq!(listed["error"], "The other side did not answer in time");
    for (call, said) in said {
        assert!(said.starts_with("worker_unreachable: "), "{call}: {said}");
    }
}
