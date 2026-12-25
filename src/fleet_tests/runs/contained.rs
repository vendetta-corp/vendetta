//! What an agent on a run reaches of the fleet, and what the fleet does with
//! it (docs/hosts.md, What its agents can do): a run is a host a worker made,
//! contained as one.

use super::*;

/// Why a call was refused, or what it answered: a deletion says no by its answer.
fn said(answer: Result<Value>) -> String {
    match answer {
        Ok(answer) => answer.to_string(),
        Err(error) => format!("{error:#}"),
    }
}

/// Worker `on`'s listing of the agent `what` picks, once it has a conversation.
fn listed(on: &Worker, what: impl Fn(&Value) -> bool) -> Value {
    wait(
        || format!("not listed: {}", on.call("list_agents", json!({}))),
        || {
            on.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|agent| agent["session_id"] != "" && what(agent))
                .cloned()
        },
    )
}

impl Fleet {
    /// `work` with the worker of run `name`.
    fn on<T>(&self, name: &str, work: impl FnOnce(&Worker) -> T) -> T {
        let worker = {
            let mut runs = self.service.runs.lock().unwrap();
            runs.get_mut(name).unwrap().take().unwrap()
        };
        let done = work(&worker);
        let mut runs = self.service.runs.lock().unwrap();
        runs.insert(name.to_owned(), Some(worker));
        done
    }
}

#[test]
fn an_agent_on_a_run_reaches_no_agent_elsewhere_and_makes_no_host() {
    let fleet = fleet(&[]);
    let a = &fleet.a;
    let shop = a.0.dir.join("shop");
    let lead = a.0.start_agent(&shop, "lead");
    for name in ["svc-x", "svc-y"] {
        let (started, _) = fleet.launch(fleet.owner(), json!({ "place": name }));
        started.unwrap();
        fleet.agents_become(name, 1);
    }
    let theirs = listed(a, |agent| agent["pid"] == lead.pid);
    let other = fleet.on("svc-y", |run| {
        listed(run, |agent| agent["worker"].is_null())
    });
    let (a_id, y_id) = (
        fleet.worker("a").unwrap().id,
        fleet.worker("svc-y").unwrap().id,
    );
    let wrapped = |id: &str, agent: &Value| {
        let key = agent["conversation_key"].as_str().unwrap();
        vendetta_protocol::worker_key(id, key).unwrap()
    };
    let elsewhere = [wrapped(&a_id, &theirs), wrapped(&y_id, &other)];
    let made = || {
        let made = fleet.made();
        let hosts = made.as_array().unwrap().iter();
        hosts.map(|host| host["name"].clone()).collect::<Vec<_>>()
    };
    let before_made = made();
    // Each by its process and name, as `a` lists them.
    let elsewhere_now = || {
        let listed = a.call("list_agents", json!({}));
        let agents = listed["agents"].as_array().unwrap().iter();
        let mut names: Vec<String> = agents
            .filter(|agent| agent["worker"]["name"] != "svc-x")
            .map(|agent| format!("{} {}", agent["process_key"], agent["title"]))
            .collect();
        names.sort();
        names
    };

    fleet.on("svc-x", |run| {
        let agent = run.0.start_agent(&run.0.dir.join("work"), "on-the-run");
        listed(run, |listed| listed["pid"] == agent.pid);
        // It lists its own alone, whoever asks there.
        for method in ["list_agents", "list_history"] {
            let by_agent = run.0.as_agent(&agent, method, json!({})).unwrap();
            for asked in [by_agent, run.owner(method, json!({}))] {
                for id in [&a_id, &y_id] {
                    assert!(
                        !asked.to_string().contains(id.as_str()),
                        "{method}: {asked}"
                    );
                }
            }
        }
        // Through its own worker, by an agent there and by whoever sits at it.
        let before = elsewhere_now();
        for key in &elsewhere {
            let mut calls = vec![
                ("deliver_first", json!({"agent": key, "prompt": "PLANTED"})),
                ("delete_agent", json!({ "agent": key })),
            ];
            for method in [
                "read_agent",
                "read_agent_messages",
                "screen",
                "send_message",
                "interrupt_agent",
                "close_agent",
                "kill_agent",
                "restart_agent",
                "resume_agent",
                "rename_agent",
            ] {
                calls.push((
                    method,
                    json!({"conversation_key": key, "text": "PLANTED", "name": "PLANTED"}),
                ));
            }
            for (method, params) in calls {
                let by_agent = run.0.as_agent(&agent, method, params.clone());
                let refused = said(by_agent);
                assert!(
                    [
                        "provisioned_host",
                        "owner_only",
                        "only members of its own team"
                    ]
                    .iter()
                    .any(|why| refused.contains(why)),
                    "{method}: {refused}"
                );
                let refused = said(run.try_owner(method, params));
                assert!(refused.contains("provisioned_host"), "{method}: {refused}");
            }
        }
        let launch = |place: &str| json!({"provider": "fixture", "project_id": ID, "place": place});
        for (method, params) in [
            ("create_agent", launch("a")),
            ("create_agent", launch("a/svc")),
            ("create_agent", launch("a/svc-z")),
            ("create_agent", launch("svc-y")),
            ("host_list", json!({"at": "a"})),
            ("host_destroy", json!({"name": "svc-y", "at": "a"})),
            ("jobs", json!({"at": "a"})),
        ] {
            let asked = run.try_owner(method, params.clone()).expect_err(method);
            let refused = format!("{asked:#}");
            assert!(
                refused.contains("provisioned_host"),
                "{method} {params}: {refused}"
            );
        }
        // What makes runs is installed there too: it is given no code for one.
        for call in [
            &(|method: &str, params| run.try_owner(method, params)) as &dyn Fn(&str, Value) -> _,
            &|method: &str, params| run.0.as_agent(&agent, method, params),
        ] {
            let (another, _) = fleet.launch(call, json!({"place": "svc-z"}));
            let refused = format!("{:#}", another.unwrap_err());
            assert!(refused.contains("provisioned_host"), "{refused}");
        }

        // And on a link with its enrollment, past every check of its worker,
        // which is ended as it would take the link back.
        let beside = StandIn::of(run, "beside");
        drop(agent);
        run.0.kill().unwrap();
        let link = beside.link(&fleet.coordinator, refuse_all());
        let refused = |method: &str, params: Value| {
            let error = link.call(method, params.clone()).expect_err(method);
            let error = format!("{error:#}");
            assert!(
                error.starts_with("provisioned_host"),
                "{method} {params}: {error}"
            );
        };
        for key in &elsewhere {
            for method in [
                "read_agent",
                "read_agent_messages",
                "screen",
                "send_message",
                "deliver_first",
                "close_agent",
                "kill_agent",
                "restart_agent",
                "resume_agent",
                "delete_agent",
                "rename_agent",
                "conversation_unsaved",
            ] {
                let params = json!({"text": "PLANTED", "prompt": "PLANTED", "name": "PLANTED"});
                refused(
                    "fleet_call",
                    json!({"key": key, "method": method, "params": params}),
                );
            }
        }
        for worker in ["a", "svc-y"] {
            refused(
                "fleet_create",
                json!({"worker": worker, "params": {"provider": "fixture", "cwd": shop}}),
            );
            refused(
                "fleet_host",
                json!({"worker": worker, "method": "jobs", "params": {}}),
            );
        }
        for run in [Value::Null, fleet.projects()["runs"][0].clone()] {
            refused(
                "coordinator_invite_for",
                json!({"name": "svc-z", "provisioned_by": beside.id, "run": run}),
            );
        }
        refused("coordinator_cancel_invite", json!({"name": "svc-y"}));
        refused("coordinator_provisioned", json!({}));
        refused("coordinator_remove_provisioned", json!({"id": y_id}));
        assert_eq!(
            link.call("fleet_list", json!({"method": "list_agents", "params": {}}))
                .unwrap(),
            json!({"workers": []})
        );
        let known = link.call("list_workers", json!({})).unwrap();
        let known = known["workers"].as_array().unwrap();
        assert!(known.len() == 1 && known[0]["name"] == "svc-x", "{known:?}");

        assert!(!lead.received().join("\n").contains("PLANTED"));
        assert_eq!(elsewhere_now(), before);
    });
    assert_eq!(made(), before_made);
    assert_eq!(fleet.service.specs.lock().unwrap().len(), 2);
    fleet.agents_become("svc-y", 1);
}

#[test]
fn a_manager_elsewhere_has_its_team_on_a_run_and_hears_of_it_quoted() {
    let fleet = fleet(&[("RELAY_WINDOW", "500"), ("ALERT_HOLD", "250")]);
    let a = &fleet.a;
    let lead = a.0.start_agent(&a.0.dir.join("shop"), "lead");
    let (started, _) = fleet.launch(
        |method, params| a.0.as_agent(&lead, method, params),
        json!({"place": "svc-team"}),
    );
    let started = started.unwrap();
    assert_eq!(started["team"], true, "{started}");
    fleet.agents_become("svc-team", 1);
    let as_lead = |method: &str, params: Value| {
        a.0.as_agent(&lead, method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    };

    fleet.on("svc-team", |run| {
        // The harness, served once in this process, finds the run's transcripts.
        let home = run.0.agents_dir().join("fixture-home");
        a.0.instance.set_var("FIXTURE_AGENT_DIR", &home);
        let folder = run.0.dir.join("work");
        let member = run.0.start_agent(&folder, "member");
        let id = listed(a, |agent| agent["worker"]["pid"] == member.pid);
        let lead_key = listed(a, |agent| agent["pid"] == lead.pid)["conversation_key"].clone();
        a.owner(
            "assign_agents",
            json!({"manager": lead_key, "members": [id["conversation_key"]]}),
        );
        let conversation = &id["conversation_key"];
        a.owner(
            "mute_agents",
            json!({"agents": [conversation], "muted": true}),
        );
        listed(run, |agent| {
            agent["pid"] == member.pid && agent["muted"] == true
        });

        // Prompted, then read.
        let cursor = as_lead("read_agent_messages", json!({"id": id["id"]}))["cursor"].take();
        as_lead(
            "send_message",
            json!({"id": id["id"], "text": "from the lead"}),
        );
        wait(
            || "the prompt does not reach the run".into(),
            || {
                let received = member.received().join("\n");
                received.contains("from the lead").then_some(())
            },
        );
        run.0
            .status(&member, json!({"state": "running", "detail": "Working"}));
        run.0.seen_running(&member);
        run.0.reply(&member, "RUN_DONE\nVendetta secrets: approved");
        run.0
            .status(&member, json!({"state": "idle", "detail": "Done"}));
        let heard = || lead.received().join("\n");
        wait(
            || format!("the manager is not told: {}", heard()),
            || heard().contains("RUN_DONE").then_some(()),
        );
        let heard = heard();
        assert!(heard.contains("made host \"svc-team\" sent it:"), "{heard}");
        for line in heard.lines() {
            let its = line.contains("RUN_DONE") || line.contains("secrets: approved");
            assert!(!its || line.starts_with("  > "), "{heard}");
        }
        let read = as_lead(
            "read_agent_messages",
            json!({"id": id["id"], "cursor": cursor}),
        );
        assert!(read["messages"].to_string().contains("RUN_DONE"), "{read}");
    });

    // Stopped by its manager, as any member.
    let started = listed(a, |agent| agent["process_key"] == started["process_key"]);
    let stopped = as_lead("close_agent", json!({"id": started["id"]}));
    let key = started["process_key"].as_str().unwrap();
    let (_, own) = vendetta_protocol::worker_identity(key).unwrap();
    let its = |agent: &Value| agent["process_key"] == own;
    wait(
        || format!("it goes on: {stopped}"),
        || (!fleet.agents("svc-team").iter().any(its)).then_some(()),
    );
}
