//! Another worker's agent moved to another model from this one, as the
//! coordinator's app asks: by its wrapped conversation, idle or not, and by
//! the owner only. What its worker refuses comes back in that worker's words.

use super::*;

#[test]
fn another_workers_agent_changes_model_by_its_conversation() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let heard = Arc::new(Mutex::new(Vec::<Value>::new()));
    let answer: Answer = {
        let heard = heard.clone();
        Arc::new(move |method, params| {
            if method != "set_agent_choice" {
                bail!("The stand-in serves no {method}");
            }
            heard.lock().unwrap().push(params.clone());
            Ok(if params["model"] == "opus" {
                json!({"id": "agent-b-1", "changed": true, "queued": false,
                    "model": "opus", "effort": null, "saved": true, "save_error": null})
            } else {
                json!({"id": "agent-b-1", "changed": false, "rejected": true,
                    "reason": "question_pending", "message": "Its own reason."})
            })
        })
    };
    let linked = other.link(&coordinator, answer);

    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let wrapped = vendetta_protocol::worker_key(&other.id, &inner).unwrap();
    let choose = |model: &str| json!({"conversation_key": wrapped, "model": model});
    let changed = a.owner("set_agent_choice", choose("opus"));
    assert_eq!(changed["changed"], true, "{changed}");
    assert_eq!(changed["model"], "opus", "{changed}");
    // The other worker's handle names nothing here.
    assert!(changed["id"].is_null(), "{changed}");
    // The other worker is asked by its own key, never the wrapped one.
    assert_eq!(
        heard.lock().unwrap()[..],
        [json!({"conversation_key": inner, "model": "opus"})]
    );
    let refused = a.owner("set_agent_choice", choose("haiku"));
    assert_eq!(refused["message"], "Its own reason.", "{refused}");

    // A program that is not the owner is refused here, before the other
    // worker runs it as its owner's.
    let before = heard.lock().unwrap().len();
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let denied =
        a.0.as_agent(&caller, "set_agent_choice", choose("opus"))
            .unwrap_err();
    assert!(denied.to_string().contains("owner_only"), "{denied:#}");
    assert_eq!(heard.lock().unwrap().len(), before);

    // One of this worker's own that has exited says so.
    let exited = a
        .try_owner(
            "set_agent_choice",
            json!({"conversation_key": inner, "model": "opus"}),
        )
        .unwrap_err();
    assert!(
        format!("{exited:#}").contains("The agent isn't running"),
        "{exited:#}"
    );
    assert_eq!(heard.lock().unwrap().len(), before);

    // Its worker out of reach is the reason given, not the agent's state.
    drop(linked);
    coordinator.cut();
    wait(
        || "the refusal names the worker".into(),
        || {
            let error = a.try_owner("set_agent_choice", choose("opus")).unwrap_err();
            format!("{error:#}")
                .contains("worker_unreachable: ")
                .then_some(())
        },
    );
}

#[test]
fn an_idle_agent_of_another_worker_takes_the_model() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = Worker::with_tmux("b", None, |_| String::new());
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let agent =
        b.0.start_agent_in_tmux(b.tmux_socket(), "Work", &project, "fleet-model");
    b.0.status(&agent, json!({"state": "idle"}));
    let seen = wait(
        || "A sees B's idle agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|listed| {
                    listed["worker"]["id"] == b_id.as_str()
                        && listed["worker"]["pid"] == agent.pid
                        && listed["state"] == "idle"
                })
                .cloned()
        },
    );
    // An `id` given as its conversation is the handle that call's connection lists.
    for field in ["conversation_key", "id"] {
        let mut choice = json!({"model": "opus"});
        choice[field] = seen["conversation_key"].clone();
        let changed = a.owner("set_agent_choice", choice);
        assert_eq!(changed["changed"], true, "{field}: {changed}");
        assert_eq!(changed["model"], "opus", "{field}: {changed}");
    }
    // Its worker's word that it switched is this one's too, with nothing else changed.
    b.0.status(&agent, json!({"state": "idle", "choice_ms": 5_000}));
    wait(
        || "A tells that B's agent switched".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|listed| listed["id"] == seen["id"] && listed["choice_ms"] == 5_000)
                .then_some(())
        },
    );
}
