//! Another worker's agent waiting for input, as this worker reads its
//! dialog and answers it through the coordinator: read by its handle, and
//! answered only by the owner, as its own agents' dialogs are.

use super::*;

#[test]
fn another_workers_agent_in_input_has_its_dialog_read_and_answered_only_by_the_owner() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");

    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let agent = b.0.start_agent(&project, "fleet-dialog");
    b.0.status(&agent, json!({"state": "input"}));
    let seen = wait(
        || "A sees B's agent waiting for input".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|listed| {
                    listed["worker"]["id"] == b_id.as_str()
                        && listed["worker"]["pid"] == agent.pid
                        && listed["state"] == "input"
                        && listed["session_id"] != ""
                })
                .cloned()
        },
    );
    // Each of these calls has a connection of its own, which finds the agent
    // by its conversation and knows it by its own handle.
    let id = &seen["conversation_key"];
    let as_listed_on_a = |answer: &Value| {
        let handle = answer["id"].as_str().unwrap_or_default();
        assert!(handle.starts_with("worker-"), "{answer}");
    };

    let read = a.owner("read_agent_dialog", json!({"id": id}));
    as_listed_on_a(&read);
    assert!(read["dialog"].is_null(), "{read}");

    let answer = json!({"id": id, "dialog_id": "none", "option": 0});
    let answered = a.owner("answer_agent_dialog", answer.clone());
    as_listed_on_a(&answered);
    assert_eq!(answered["answered"], false, "{answered}");

    // An agent of A's is refused here, before B runs it as its owner's.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let refused =
        a.0.as_agent(&caller, "answer_agent_dialog", answer)
            .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused:#}");
}

/// A permission dialog, a plan too, is answered by the owner's own apps, whether
/// its agent is on the app's worker or another.
#[test]
fn the_owners_own_apps_answer_a_dialog_wherever_its_agent_runs() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // A plugin of A's on its connection: one that relays the owner's decisions
    // (their app), or another.
    let plugin = |relays: bool| {
        a.0.run(|| {
            let host = vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux")));
            crate::control::methods::Control::new(host.unwrap())
                .supervised(|| true)
                .relays_owner(move || relays)
        })
    };
    let (mut app, mut other) = (plugin(true), plugin(false));
    let (plan, call) = ("a".repeat(32), "b".repeat(32));
    for (worker, name) in [(&a, "a"), (&b, "b")] {
        let project = worker.0.dir.join(format!("{name}-planning"));
        std::fs::create_dir_all(project.join(".git")).unwrap();
        let agent = worker.0.start_agent(&project, &format!("planning-{name}"));
        let file = worker
            .0
            .agents_dir()
            .join(format!("approvals-{}", agent.pid));
        let open = |plan_told: bool| {
            let mut asks = json!({"id": plan, "tool": "ExitPlanMode", "input": {}, "reason": null});
            if plan_told {
                asks["plan"] = json!("# Made up");
            }
            let shell =
                json!({"id": call, "tool": "bash", "input": {"command": "true"}, "reason": null});
            std::fs::write(&file, json!([asks, shell]).to_string()).unwrap();
            worker.0.status(&agent, json!({"state": "approval"}));
        };
        open(true);
        // The agent as each lists it, by its own handle.
        let asking = |control: &mut crate::control::methods::Control| {
            wait(
                || format!("A sees {name}'s agent ask"),
                || {
                    let listed = a.0.run(|| control.call("list_agents", json!({}))).unwrap();
                    let mut agents = listed["agents"].as_array().unwrap().iter();
                    let seen = agents
                        .find(|one| one["pid"] == agent.pid || one["worker"]["pid"] == agent.pid);
                    let seen = seen.filter(|one| one["state"] == "approval");
                    seen.map(|one| one["id"].clone())
                },
            )
        };
        let (from_app, from_other) = (asking(&mut app), asking(&mut other));
        let mut answer = |relays: bool, approval: &str, allow: bool| {
            let (control, id) = if relays {
                (&mut app, &from_app)
            } else {
                (&mut other, &from_other)
            };
            let params = json!({"id": id, "approval_id": approval, "allow": allow});
            a.0.run(|| control.call("answer_agent_approval", params))
        };
        for told in [true, false] {
            open(told);
            for (asked, allow) in [(&plan, true), (&plan, false), (&call, true), (&call, false)] {
                let refused = answer(false, asked, allow);
                let refused = refused.unwrap_err().to_string();
                assert!(refused.starts_with("owner_only:"), "{name}: {refused}");
            }
        }
        assert!(file.exists(), "{name}: it stays open");
        // A permission dialog opens, and closes with the owner's answer.
        let answered = answer(true, &call, true).unwrap();
        assert_eq!(answered["answered"], true, "{name}: {answered}");
        open(true);
        let answered = answer(true, &plan, true).unwrap();
        assert_eq!(answered["answered"], true, "{name}: {answered}");
        assert!(!file.exists(), "{name}: it reached the agent");

        // One its terminal shows, which is gone here.
        worker.0.status(&agent, json!({"state": "input"}));
        let pick = |id: &Value| json!({"id": id, "dialog_id": "none", "option": 0});
        let choose = |control: &mut crate::control::methods::Control, id: &Value| {
            a.0.run(|| control.call("answer_agent_dialog", pick(id)))
        };
        let refused = choose(&mut other, &from_other).unwrap_err().to_string();
        assert!(refused.starts_with("owner_only:"), "{name}: {refused}");
        let passed = choose(&mut app, &from_app).unwrap();
        assert_eq!(passed["rejected"], true, "{name}: {passed}");
    }
}

/// Of an agent without a terminal, an MCP server's form (a question no call asks) is answered by the
/// owner alone, and its planning ended by them alone, whichever computer they or another ask from.
#[test]
fn a_form_and_the_end_of_planning_are_the_owners_wherever_the_agent_runs() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let project = b.0.dir.join("headless-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let agent = b.0.start_agent(&project, "headless");
    let question = b.0.agents_dir().join(format!("question-{}", agent.pid));
    let shown = "a".repeat(32);
    let open = |call: Option<&str>| {
        let item = json!({"id": "0", "question": "It asks", "options": [{"label": "Accept"}]});
        let card = json!({"question": {"id": shown, "questions": [item]}, "call": call});
        std::fs::write(&question, card.to_string()).unwrap();
        b.0.status(&agent, json!({"state": "input", "headless": true}));
    };
    let idle = || {
        b.0.status(&agent, json!({"state": "idle", "headless": true}))
    };
    let (from_a, from_b) = (
        a.0.start_agent(&a.0.dir, "a-caller"),
        b.0.start_agent(&b.0.dir, "b-caller"),
    );
    // Where its calls are made, its own agent there, and the agent by the name it has there.
    let sides: Vec<_> = [("a", &a, &from_a), ("b", &b, &from_b)]
        .into_iter()
        .map(|(name, worker, caller)| {
            idle();
            let id = wait(
                || format!("{name} lists the agent as one without a terminal"),
                || {
                    let listed = worker.call("list_agents", json!({}));
                    let mut agents = listed["agents"].as_array().unwrap().iter();
                    let seen = agents
                        .find(|one| one["pid"] == agent.pid || one["worker"]["pid"] == agent.pid);
                    let seen = seen.filter(|one| one["headless"] == true);
                    seen.map(|one| one["conversation_key"].clone())
                },
            );
            (name, worker, caller, id)
        })
        .collect();
    for (name, worker, caller, id) in &sides {
        let params = json!({"id": id, "question_id": shown,
            "answers": [{"id": "0", "selected_options": ["Accept"]}]});
        let answers = || {
            worker
                .0
                .as_agent(caller, "answer_agent_question", params.clone())
        };
        open(None);
        let refused = format!("{:#}", answers().unwrap_err());
        assert!(refused.contains("owner_only: "), "{name}: {refused}");
        assert!(question.exists(), "{name}: it stays open");
        let answered = worker.owner("answer_agent_question", params.clone());
        assert_eq!(answered["submitted"], true, "{name}: {answered}");
        // One a call asks, a manager answers too.
        open(Some("call"));
        let answered = answers().unwrap();
        assert_eq!(answered["submitted"], true, "{name}: {answered}");
        assert!(!question.exists(), "{name}: it reached the agent");
        // None is open any more: nothing says whose it was.
        let refused = format!("{:#}", answers().unwrap_err());
        assert!(refused.contains("owner_only: "), "{name}: {refused}");

        idle();
        let says = |text: &str| json!({"id": id, "text": text});
        let off = says("/plan off");
        for (what, sent, owners) in [
            (
                "ends it",
                worker.0.as_agent(caller, "send_message", off.clone()),
                true,
            ),
            (
                "begins it",
                worker.0.as_agent(caller, "send_message", says("/plan")),
                false,
            ),
            (
                "the owner ends it",
                worker.try_owner("send_message", off),
                false,
            ),
        ] {
            match sent {
                Ok(sent) => assert!(
                    !owners && sent["submitted"] == true,
                    "{name}, {what}: {sent}"
                ),
                Err(error) => {
                    let refused = format!("{error:#}");
                    let said = refused.contains("owner_only: ");
                    assert!(owners && said, "{name}, {what}: {refused}");
                }
            }
        }
    }
}
