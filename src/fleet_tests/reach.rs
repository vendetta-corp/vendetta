//! Every call the table says is an agent's (`vendetta_protocol::reach`), made
//! on one worker about another's agent: it runs on that worker, by its own
//! names, and only for whom the table lets ask. While its worker is out of
//! reach that is the reason given, and a call that is this worker's alone
//! says so.

use super::*;
use vendetta_protocol::reach::{Asker, of_agents};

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
                    heard.lock().unwrap().push((method.to_owned(), params));
                    json!({"id": "theirs", "agents": agents})
                }
            })
        })
    }

    fn last(&self) -> Option<(String, Value)> {
        self.heard.lock().unwrap().last().cloned()
    }
}

/// `method`'s arguments with `key` in each of `names`, and what it needs beside.
fn naming(method: &str, names: &[&str], key: &str) -> Value {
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

    // Its worker dropped off: the coordinator says so, by its name.
    drop(linked);
    let error = wait(
        || "the coordinator drops the other worker".into(),
        || {
            a.try_owner(
                "set_agent_choice",
                json!({"conversation_key": wrapped, "model": "opus"}),
            )
            .err()
            .map(|error| format!("{error:#}"))
            .filter(|error| error.contains("worker_unreachable: "))
        },
    );
    assert!(
        error.contains("worker_unreachable: other is not linked to the coordinator now"),
        "{error}"
    );
    assert!(!error.contains(&other.id), "{error}");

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
