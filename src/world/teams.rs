//! Teams through the worker (once `tests/teams.py`): a manager launched with
//! members and a request, briefed once; assigning, releasing, and the
//! managers told; refusals; muting; a manager's own agents, choices, and
//! deletions; nested teams. Every agent is a fixture that logs its input.

use super::*;
use vendetta_protocol::Topic;

const UNKNOWN: &str = "vendetta:conversation:v1/7:fixture/7:unknown";

fn refused(result: anyhow::Result<Value>, why: &str) {
    let error = format!("{:#}", result.expect_err(why));
    assert!(error.contains(why), "{why}: {error}");
}

fn keys(values: &Value) -> Vec<String> {
    values
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect()
}

/// Waits for `agent` to have taken text past `before` that `check` accepts; that text.
fn told(agent: &Agent, before: usize, check: impl Fn(&str) -> bool) -> String {
    let mut text = String::new();
    wait("the agent is told", || {
        text = agent.typed().get(before..).unwrap_or_default().to_owned();
        check(&text)
    });
    text
}

fn world() -> (World, PathBuf) {
    let world = World::with_tmux();
    world.configure(
        "[harnesses]\ndefault = \"fixture\"\n[workflows.default.team]\nfixture = { effort = \"high\" }\n[master.start]\n",
    );
    let work = world.project("work");
    (world, work)
}

#[test]
fn a_manager_starts_with_its_team_is_briefed_once_and_members_move() {
    let (world, work) = world();
    let master = vendetta_protocol_rt::master_directory();
    std::fs::create_dir_all(&master).unwrap();
    let a = world.start("work", "a", &work, "team-a");
    let b = world.start("work", "b", &work, "team-b");
    let c = world.start("work", "c", &work, "team-c");
    let d = world.start("work", "d", &work, "team-d");
    let boss = world.start(vendetta_protocol::CHATS, "boss", &master, "team-boss");
    let key = |agent: &Agent| agent.key();
    let listed = world.agents();
    for agent in [&a, &b, &c, &d, &boss] {
        let entry = &listed[&key(agent)];
        assert_eq!(
            entry["master"].as_bool().unwrap_or(false),
            agent.pid == boss.pid,
            "{entry}"
        );
        assert_eq!(
            (&entry["manager"], &entry["managers"], &entry["muted"]),
            (&json!(false), &json!([]), &json!(false))
        );
    }

    // A manager starts with its team and is briefed once with the request.
    let teams_events = world.events(&[Topic::Teams]);
    drain_events(&teams_events);
    let receipt = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "manager": true,
                   "members": [key(&a), key(&b)], "task": "Ship the release",
                   "team": {"fixture": {"model": "team-model"}}}),
        )
        .unwrap();
    assert_eq!(
        (&receipt["manager"], &receipt["briefed"]),
        (&json!(true), &json!(true)),
        "{receipt}"
    );
    let manager = world.created(&receipt);
    let lead = receipt["conversation_key"].as_str().unwrap().to_owned();
    assert_eq!(lead, manager.key());
    let brief = told(&manager, 0, |text| text.contains("Ship the release"));
    for text in [
        "You are the manager for the",
        "manager for the work project",
        &key(&a),
        &key(&b),
        "The owner's request:",
    ] {
        assert!(brief.contains(text), "{text}: {brief}");
    }
    // How a manager works is the default workflow's: the fixture has no
    // system channel, so it is typed once, ahead of the brief.
    assert_eq!(
        brief.matches("You are a Vendetta manager").count(),
        1,
        "{brief}"
    );
    let read = world
        .call("agent_instructions", json!({"key": lead}))
        .unwrap();
    assert_eq!(read["roles"], json!(["manager"]));
    let text = read["text"].as_str().unwrap();
    assert!(
        text.contains("You are a Vendetta manager") && text.contains("## default"),
        "{text}"
    );
    let teams = world.call("teams", json!({})).unwrap()["teams"].clone();
    assert_eq!(
        teams,
        json!([{"manager": lead, "members": [key(&a), key(&b)], "choices": {"fixture": {"model": "team-model"}}, "team_updates": false}])
    );
    let placed = world.agents();
    assert_eq!(
        (&placed[&lead]["manager"], &placed[&lead]["managers"]),
        (&json!(true), &json!([]))
    );
    assert_eq!(placed[&key(&a)]["managers"], json!([lead]));
    assert_eq!(placed[&key(&b)]["managers"], json!([lead]));
    assert_eq!(placed[&key(&c)]["managers"], json!([]));
    let history = world.history();
    assert_eq!(history[&key(&a)]["managers"], json!([lead]));
    assert_eq!(history[&lead]["manager"], true);
    expect_event(&teams_events, "teams");
    // Vendetta names it from the request, never the brief.
    assert_eq!(placed[&lead]["title"], "Ship the release");
    assert_eq!(history[&lead]["title"], "Ship the release");
    assert_eq!(
        manager.typed().matches("Ship the release").count(),
        1,
        "briefed twice"
    );

    // A member at work makes its idle manager team working, in every listing.
    let marks = || {
        let live = world.agents();
        let history = world.history();
        let overview = world.call("overview", json!({})).unwrap();
        let working = overview["running"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["conversation_key"] == lead)
            .map(|agent| agent["state"].clone())
            .unwrap_or(Value::Null);
        (
            live[&lead]["team_working"].clone(),
            live[&lead]["state"].clone(),
            history[&lead]["team_working"].clone(),
            working,
            live[&key(&a)]["team_working"].clone(),
        )
    };
    // The overview reads the newest scan, which may predate the change.
    let settles = |what: &str, expected: (Value, Value, Value, Value, Value)| {
        let mut last = None;
        wait(what, || {
            let now = marks();
            let done = now == expected;
            last = Some(now);
            done
        });
        assert_eq!(last.unwrap(), expected);
    };
    world.status(&a, json!({"state": "running"}));
    settles(
        "the manager reads team working",
        (
            json!(true),
            json!("idle"),
            json!(true),
            json!("team_working"),
            json!(false),
        ),
    );
    world.status(&a, json!({"state": "idle"}));
    settles(
        "the manager reads idle",
        (
            json!(false),
            json!("idle"),
            json!(false),
            Value::Null,
            json!(false),
        ),
    );

    // Refusals change nothing.
    for (arguments, why) in [
        (
            json!({"manager": key(&a), "members": [lead]}),
            "cannot join the team of a manager",
        ),
        (
            json!({"manager": key(&c), "members": [key(&boss)]}),
            "The Master",
        ),
        (
            json!({"manager": key(&boss), "members": [key(&c)]}),
            "The Master",
        ),
        (
            json!({"manager": key(&c), "members": [key(&c)]}),
            "cannot manage itself",
        ),
        (
            json!({"manager": key(&c), "members": [key(&d), key(&d)]}),
            "named twice",
        ),
        (
            json!({"manager": key(&c), "members": [UNKNOWN]}),
            "Unknown agent",
        ),
    ] {
        refused(world.call("assign_agents", arguments), why);
    }
    assert_eq!(world.call("teams", json!({})).unwrap()["teams"], teams);
    refused(
        world.call("team", json!({"manager": key(&c)})),
        "manages no team",
    );
    let create = |extra: Value| {
        let mut arguments = json!({"provider": "fixture", "cwd": work, "project": "work"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        world.call("create_agent", arguments)
    };
    refused(create(json!({"members": [key(&c)]})), "Only a manager");
    refused(
        create(json!({"team": {"fixture": {"effort": "high"}}})),
        "Only a manager",
    );
    refused(
        create(json!({"manager": true, "team": {"fixture": {"effort": "enormous"}}})),
        "effort is one of",
    );
    refused(
        create(json!({"placement": "terminal", "manager": true})),
        "not a terminal window",
    );

    // A first message for a plain agent: sent once it takes input, once.
    let first = create(json!({"prompt": "Plan the groceries"})).unwrap();
    assert_eq!(first["prompted"], true, "{first}");
    assert!(first.get("manager").is_none(), "{first}");
    let groceries = world.created(&first);
    told(&groceries, 0, |text| text.contains("Plan the groceries"));
    assert_eq!(groceries.typed().matches("Plan the groceries").count(), 1);
    refused(
        create(json!({"manager": true, "prompt": "x"})),
        "request (task)",
    );
    refused(create(json!({"prompt": "   "})), "first message is 1 to");
    refused(
        create(json!({"prompt": "x", "placement": "terminal", "project": ""})),
        "not a terminal window",
    );
    groceries.kill();
    wait("the first-message agent ends", || {
        !world.agents().contains_key(&groceries.key())
    });

    // A second manager adds itself; the first keeps the member; the new one is briefed.
    let title = world.agents()[&key(&c)]["title"].clone();
    drain_events(&teams_events);
    let before = c.typed().len();
    let moved = world
        .call(
            "assign_agents",
            json!({"manager": key(&c), "members": [key(&b)]}),
        )
        .unwrap();
    assert_eq!(
        (&moved["members"], &moved["notified"]),
        (&json!([key(&b)]), &json!(true)),
        "{moved}"
    );
    let text = told(&c, before, |text| {
        text.contains("You are the manager for the")
    });
    assert!(text.contains(&key(&b)), "{text}");
    expect_event(&teams_events, "teams");
    let teams = world.call("teams", json!({})).unwrap();
    assert_eq!(teams["managers"][key(&b)], json!([lead, key(&c)]));
    assert_eq!(world.agents()[&key(&b)]["managers"], json!([lead, key(&c)]));
    assert_eq!(world.agents()[&key(&c)]["title"], title);

    // A cycle through either manager refuses.
    refused(
        world.call(
            "assign_agents",
            json!({"manager": key(&b), "members": [key(&c)]}),
        ),
        "cannot join the team of a manager",
    );
    refused(
        world.call(
            "set_managers",
            json!({"agent": key(&c), "managers": [key(&b)]}),
        ),
        "cannot join the team of a manager",
    );

    // Released by one manager, it stays in the other's; only that one is told.
    let (before, lead_before) = (c.typed().len(), manager.typed().len());
    let released = world
        .call(
            "release_agents",
            json!({"agents": [key(&b)], "manager": key(&c)}),
        )
        .unwrap();
    assert_eq!(
        (&released["released"], &released["notified"]),
        (&json!([key(&b)]), &json!(true))
    );
    let text = told(&c, before, |text| text.contains("left your team"));
    assert!(text.contains(&key(&b)), "{text}");
    assert_eq!(world.agents()[&key(&b)]["managers"], json!([lead]));
    assert!(!manager.typed()[lead_before..].contains("left your team"));

    // The owner sets the exact managers: added and removed are each told.
    let (before, lead_before) = (c.typed().len(), manager.typed().len());
    let exact = world
        .call(
            "set_managers",
            json!({"agent": key(&b), "managers": [key(&c)]}),
        )
        .unwrap();
    assert_eq!(exact["managers"], json!([key(&c)]));
    assert_eq!(exact["added"], json!([key(&c)]));
    assert_eq!(
        (&exact["removed"], &exact["notified"]),
        (&json!([lead]), &json!(true))
    );
    told(&c, before, |text| text.contains(&key(&b)));
    told(&manager, lead_before, |text| {
        text.contains("left your team")
    });
    let cleared = world
        .call("set_managers", json!({"agent": key(&b), "managers": []}))
        .unwrap();
    assert_eq!(cleared["removed"], json!([key(&c)]));
    assert_eq!(world.agents()[&key(&b)]["managers"], json!([]));
    world
        .call(
            "assign_agents",
            json!({"manager": key(&c), "members": [key(&b)]}),
        )
        .unwrap();

    // Release frees a member and tells its manager; releasing a manager dismisses it.
    let before = c.typed().len();
    let released = world
        .call("release_agents", json!({"agents": [key(&b)]}))
        .unwrap();
    assert_eq!(
        (&released["released"], &released["notified"]),
        (&json!([key(&b)]), &json!(true))
    );
    told(&c, before, |text| {
        text.contains("left your team") && text.contains(&key(&b))
    });
    let dismissed = world
        .call("release_agents", json!({"agents": [key(&c)]}))
        .unwrap();
    assert_eq!(
        (&dismissed["dismissed"], &dismissed["released"]),
        (&json!([key(&c)]), &json!([]))
    );
    // The owner's rename wins over the request's name; an empty one never brings it back.
    world
        .call(
            "rename_agent",
            json!({"conversation_key": lead, "name": "Owner name"}),
        )
        .unwrap();
    assert_eq!(world.agents()[&lead]["title"], "Owner name");
    world
        .call(
            "rename_agent",
            json!({"conversation_key": lead, "name": ""}),
        )
        .unwrap();
    let title = world.agents()[&lead]["title"].clone();
    assert!(
        title != "Owner name" && title != "Ship the release",
        "{title}"
    );

    // Assigning by process key; `team` lists members; only an agent adopts.
    let assigned = world
        .call(
            "assign_agents",
            json!({"manager": lead, "members": [key(&d)]}),
        )
        .unwrap();
    assert_eq!(assigned["members"], json!([key(&d)]));
    let team = world.call("team", json!({"manager": lead})).unwrap();
    assert_eq!(team["manager"]["conversation_key"], lead);
    let members: Vec<_> = team["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["conversation_key"].clone())
        .collect();
    assert_eq!(members, [json!(key(&a)), json!(key(&d))]);
    refused(
        world.call("assign_agents", json!({"members": [key(&c)]})),
        "not an agent",
    );
    assert_eq!(
        keys(
            &world
                .call("release_agents", json!({"agents": [key(&d)]}))
                .unwrap()["released"]
        ),
        [key(&d)]
    );
}

/// A manager with member `a`, and plain agents `c` and `d`.
fn led(world: &World, work: &Path) -> (Agent, Agent, Agent, Agent) {
    let a = world.start("work", "a", work, "team-a");
    let c = world.start("work", "c", work, "team-c");
    let d = world.start("work", "d", work, "team-d");
    let receipt = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "manager": true,
                   "members": [a.key()], "task": "Ship the release",
                   "team": {"fixture": {"model": "team-model"}}}),
        )
        .unwrap();
    let manager = world.created(&receipt);
    told(&manager, 0, |text| text.contains("Ship the release"));
    (manager, a, c, d)
}

/// A form (`fit`) names a model and effort by what most computers start with:
/// where the model takes another effort, it starts at its own. Any other start
/// names its own, and is told.
#[test]
fn a_forms_start_runs_on_what_it_names_and_drops_an_effort_its_model_does_not_take() {
    let (world, work) = world();
    let (manager, ..) = led(&world, &work);
    let start = |model: &str| {
        json!({"provider": "fixture", "cwd": work, "project": "work", "model": model,
               "effort": "low", "fit": true})
    };
    let strict = || {
        json!({"provider": "fixture", "cwd": work, "project": "work",
                           "model": "solo", "effort": "low"})
    };
    let args = |receipt: &Value| world.created(receipt).args();
    let own = args(&world.call("create_agent", start("named")).unwrap());
    for arg in ["--thinking=low", "--model=named"] {
        assert!(own.contains(&arg.to_owned()), "{own:?}");
    }
    let solo = args(&world.call("create_agent", start("solo")).unwrap());
    assert!(solo.contains(&"--model=solo".to_owned()), "{solo:?}");
    assert!(
        !solo.iter().any(|arg| arg.starts_with("--thinking")),
        "{solo:?}"
    );
    // An iPhone app from before `fit` says in `shown` what nobody picked.
    let older = |more: Value| {
        let mut start = json!({"provider": "fixture", "cwd": work, "project": "work"});
        let start_args = start.as_object_mut().unwrap();
        start_args.extend(more.as_object().unwrap().clone());
        args(&world.call("create_agent", start).unwrap())
    };
    let shown = older(json!({"shown": {"model": "named", "effort": "low"}}));
    let picked = older(json!({"model": "named", "shown": {"effort": "low"}}));
    for args in [shown, picked] {
        for arg in ["--thinking=low", "--model=named"] {
            assert!(args.contains(&arg.to_owned()), "{args:?}");
        }
    }
    let solo = older(json!({"shown": {"model": "solo", "effort": "low"}}));
    assert!(
        !solo.iter().any(|arg| arg.starts_with("--thinking")),
        "{solo:?}"
    );
    for started in [
        world.call("create_agent", strict()),
        world.call_as(&manager, "create_agent", strict()),
    ] {
        refused(started, "no such effort");
    }
}

#[test]
fn a_managers_agents_join_its_team_muted_on_its_choices_and_it_deletes_only_its_own() {
    let (world, work) = world();
    let (manager, a, c, d) = led(&world, &work);
    let lead = manager.key();
    let before = manager.typed().len();
    let as_manager = |method: &str, arguments: Value| world.call_as(&manager, method, arguments);
    let create = |extra: Value| {
        let mut arguments = json!({"provider": "fixture", "cwd": work, "project": "work"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        as_manager("create_agent", arguments)
    };

    // What it creates joins its team, muted, on the team's model and effort.
    let created = create(json!({})).unwrap();
    assert_eq!(created["muted"], true, "{created}");
    let joined = world.created(&created);
    let new = joined.key();
    assert_eq!(world.agents()[&new]["muted"], true);
    let args = joined.args();
    for arg in ["--thinking=high", "--model=team-model"] {
        assert!(args.contains(&arg.to_owned()), "{args:?}");
    }
    wait("the created agent joins", || {
        world.call("teams", json!({})).unwrap()["teams"]
            == json!([{"manager": lead, "members": [a.key(), new],
                       "choices": {"fixture": {"model": "team-model"}}, "team_updates": false}])
    });
    // What it adopts joins without telling it; `team` is its own.
    let adopted = as_manager("assign_agents", json!({"members": [c.key()]})).unwrap();
    assert_eq!(
        (&adopted["members"], &adopted["notified"]),
        (&json!([c.key()]), &json!(false))
    );
    assert_eq!(
        as_manager("team", json!({})).unwrap()["manager"]["conversation_key"],
        lead
    );
    assert_eq!(
        manager.typed().len(),
        before,
        "a manager was told of its own change"
    );

    // Muting: the manager its own members only; the owner any agent.
    let mutes = world.events(&[Topic::Agents, Topic::History]);
    drain_events(&mutes);
    assert_eq!(
        as_manager("mute_agents", json!({"agents": [c.key()], "muted": true})).unwrap(),
        json!({"agents": [c.key()], "muted": true})
    );
    expect_event(&mutes, "agents");
    expect_event(&mutes, "history");
    refused(
        as_manager("mute_agents", json!({"agents": [d.key()], "muted": true})),
        "only members of its own team",
    );
    assert_eq!(
        as_manager("mute_agents", json!({"agents": [new], "muted": false})).unwrap(),
        json!({"agents": [new], "muted": false})
    );
    let process = world.agents()[&d.key()]["process_key"].clone();
    assert_eq!(
        world
            .call("mute_agents", json!({"agents": [process], "muted": true}))
            .unwrap(),
        json!({"agents": [d.key()], "muted": true})
    );
    refused(
        world.call(
            "mute_agents",
            json!({"agents": [a.key(), UNKNOWN], "muted": true}),
        ),
        "Unknown agent",
    );
    let muted: std::collections::HashMap<String, bool> = world
        .agents()
        .into_iter()
        .map(|(key, agent)| (key, agent["muted"].as_bool().unwrap()))
        .collect();
    let want: std::collections::HashMap<String, bool> = [
        (lead.clone(), false),
        (a.key(), false),
        (c.key(), true),
        (d.key(), true),
        (new.clone(), false),
    ]
    .into();
    assert_eq!(muted, want);
    let history = world.history();
    assert_eq!(
        (&history[&c.key()]["muted"], &history[&a.key()]["muted"]),
        (&json!(true), &json!(false))
    );
    let team = world.call("team", json!({"manager": lead})).unwrap();
    let shown: std::collections::HashMap<String, Value> = team["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| {
            (
                member["conversation_key"].as_str().unwrap().to_owned(),
                member["muted"].clone(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (a.key(), json!(false)),
            (new.clone(), json!(false)),
            (c.key(), json!(true))
        ]
        .into()
    );
    world
        .call(
            "mute_agents",
            json!({"agents": [c.key(), d.key()], "muted": false}),
        )
        .unwrap();
    assert!(world.agents().values().all(|agent| agent["muted"] == false));

    // Model and effort: the team's unless named; an unknown effort starts nothing.
    let options = world.call("launch_options", json!({})).unwrap();
    let fixture = options["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["provider"] == "fixture")
        .unwrap();
    assert_eq!(fixture["team"], json!({"model": null, "effort": "high"}));
    let chosen = create(json!({"effort": "low", "model": "fixture-model"})).unwrap();
    let spare = world.created(&chosen);
    let args = spare.args();
    for arg in ["--thinking=low", "--model=fixture-model"] {
        assert!(args.contains(&arg.to_owned()), "{args:?}");
    }
    refused(create(json!({"effort": "enormous"})), "effort is one of");

    // A manager changes its own team's choices; the owner any manager's.
    assert_eq!(
        as_manager(
            "set_team_choice",
            json!({"provider": "fixture", "model": "team-model", "effort": "low"})
        )
        .unwrap(),
        json!({"manager": lead, "choices": {"fixture": {"model": "team-model", "effort": "low"}}})
    );
    let third = world.created(&create(json!({})).unwrap());
    let args = third.args();
    for arg in ["--thinking=low", "--model=team-model"] {
        assert!(args.contains(&arg.to_owned()), "{args:?}");
    }
    refused(
        as_manager(
            "set_team_choice",
            json!({"manager": d.key(), "provider": "fixture", "effort": "low"}),
        ),
        "",
    );
    refused(
        as_manager(
            "set_team_choice",
            json!({"provider": "fixture", "effort": "enormous"}),
        ),
        "effort is one of",
    );
    refused(
        world.call("set_team_choice", json!({"provider": "fixture"})),
        "caller is not an agent",
    );
    refused(
        world.call(
            "set_team_choice",
            json!({"manager": d.key(), "provider": "fixture", "effort": "low"}),
        ),
        "manages no team",
    );
    assert_eq!(
        world
            .call(
                "set_team_choice",
                json!({"manager": lead, "provider": "fixture"})
            )
            .unwrap(),
        json!({"manager": lead, "choices": {}})
    );
    assert_eq!(
        world.call("team", json!({"manager": lead})).unwrap()["choices"],
        json!({})
    );

    // Deleting: a manager deletes only its own members, never a kept one.
    let deleted = |result: anyhow::Result<Value>| result.unwrap();
    let refusal = deleted(as_manager("delete_agent", json!({"agent": d.key()})));
    assert!(
        refusal["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("own team"),
        "{refusal}"
    );
    world
        .call(
            "keep_agents",
            json!({"agents": [spare.key()], "kept": true}),
        )
        .unwrap();
    let refusal = deleted(as_manager("delete_agent", json!({"agent": spare.key()})));
    assert!(
        refusal["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("keeps"),
        "{refusal}"
    );
    world
        .call(
            "keep_agents",
            json!({"agents": [spare.key()], "kept": false}),
        )
        .unwrap();
    let gone = deleted(as_manager("delete_agent", json!({"agent": spare.key()})));
    assert_eq!(
        (&gone["agent"], &gone["deleted"]),
        (&json!(spare.key()), &json!(true)),
        "{gone}"
    );
    assert!(!spare.alive(), "the deleted member still runs");
    wait("the deleted member leaves the history", || {
        !world.history().contains_key(&spare.key())
    });
    let members: Vec<Value> = world.call("team", json!({"manager": lead})).unwrap()["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["conversation_key"].clone())
        .collect();
    assert_eq!(
        members,
        [
            json!(a.key()),
            json!(new),
            json!(c.key()),
            json!(third.key())
        ]
    );

    // An Unknown member the guarded stop refuses is closed and deleted all the same.
    world.status(&third, json!({"state": "unknown", "detail": ""}));
    assert_eq!(world.agents()[&third.key()]["state"], "unknown");
    let gone = deleted(as_manager("delete_agent", json!({"agent": third.key()})));
    assert_eq!(gone["deleted"], true, "{gone}");
    assert!(!world.agents().contains_key(&third.key()));
}

#[test]
fn nested_teams_start_brief_refuse_cycles_and_delete_bottom_up() {
    let (world, work) = world();
    let (manager, a, c, _d) = led(&world, &work);
    let lead = manager.key();
    let create_as = |agent: &Agent, extra: Value| {
        let mut arguments = json!({"provider": "fixture", "cwd": work, "project": "work"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        world.call_as(agent, "create_agent", arguments)
    };

    // A manager's create --manager starts a sub-manager in its team, muted,
    // briefed with its manager.
    let receipt = create_as(&manager, json!({"manager": true, "task": "Fix the API"})).unwrap();
    assert_eq!(
        (&receipt["manager"], &receipt["briefed"], &receipt["muted"]),
        (&json!(true), &json!(true), &json!(true)),
        "{receipt}"
    );
    let sub = world.created(&receipt);
    let sub_key = sub.key();
    let listed = &world.agents()[&sub_key];
    assert_eq!(
        (&listed["manager"], &listed["managers"], &listed["muted"]),
        (&json!(true), &json!([lead]), &json!(true))
    );
    // It runs as its manager's members do.
    assert!(
        sub.args().contains(&"--thinking=high".to_owned()),
        "{:?}",
        sub.args()
    );
    let brief = told(&sub, 0, |text| text.contains("Fix the API"));
    for text in [
        "You are the manager for the",
        &lead,
        "never the owner",
        "Your manager's request:",
    ] {
        assert!(brief.contains(text), "{text}: {brief}");
    }
    assert!(!brief.contains("The owner's request"), "{brief}");
    let teams = world.call("teams", json!({})).unwrap()["teams"].clone();
    let by_manager = |teams: &Value, manager: &str| {
        teams
            .as_array()
            .unwrap()
            .iter()
            .find(|team| team["manager"] == manager)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        by_manager(&teams, &lead)["members"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
        &json!(sub_key)
    );
    assert_eq!(
        by_manager(&teams, &sub_key),
        json!({"manager": sub_key, "members": [], "choices": {}, "team_updates": false})
    );
    let team = world.call("team", json!({"manager": lead})).unwrap();
    for member in team["members"].as_array().unwrap() {
        let is_sub = member["conversation_key"] == sub_key;
        assert_eq!(
            member["manager"].as_bool().unwrap_or(false),
            is_sub,
            "{member}"
        );
        if is_sub {
            assert_eq!(member["managers"], json!([lead]));
        }
    }

    // The sub-manager's own agents join its team, not its manager's.
    let made = create_as(&sub, json!({})).unwrap();
    assert_eq!(made["muted"], true);
    let deep = world.created(&made);
    let deep_key = deep.key();
    wait("the agent joins the sub-manager's team", || {
        world.agents()[&deep_key]["managers"] == json!([sub_key])
    });
    let own = world.call_as(&sub, "team", json!({})).unwrap();
    assert_eq!(own["manager"]["conversation_key"], sub_key);
    let members: Vec<_> = own["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["conversation_key"].clone())
        .collect();
    assert_eq!(members, [json!(deep_key)]);

    // Cycles refuse at any depth, from agents and the owner alike.
    let boss = {
        let master = vendetta_protocol_rt::master_directory();
        std::fs::create_dir_all(&master).unwrap();
        world.start(vendetta_protocol::CHATS, "boss", &master, "team-boss")
    };
    refused(
        world.call_as(&sub, "assign_agents", json!({"members": [lead]})),
        "cannot join the team of a manager",
    );
    for (arguments, why) in [
        (
            json!({"manager": deep_key, "members": [lead]}),
            "cannot join the team of a manager",
        ),
        (
            json!({"manager": sub_key, "members": [lead]}),
            "cannot join the team of a manager",
        ),
        (
            json!({"manager": sub_key, "members": [boss.key()]}),
            "The Master",
        ),
    ] {
        refused(world.call("assign_agents", arguments), why);
    }

    // Released, a sub-manager keeps its own team and mute; both are told, once.
    let (before, sub_before) = (manager.typed().len(), sub.typed().len());
    let released = world
        .call("release_agents", json!({"agents": [sub_key]}))
        .unwrap();
    assert_eq!(
        (&released["released"], &released["dismissed"]),
        (&json!([sub_key]), &json!([]))
    );
    assert_eq!(
        (&released["notified"], &released["members_notified"]),
        (&json!(true), &json!([sub_key]))
    );
    told(&manager, before, |text| text.contains("left your team"));
    let text = told(&sub, sub_before, |text| {
        text.contains("You report to the owner again")
    });
    assert!(
        text.contains(&lead) && text.contains("still muted"),
        "{text}"
    );
    let placed = world.agents();
    assert_eq!(
        (
            &placed[&sub_key]["managers"],
            &placed[&deep_key]["managers"]
        ),
        (&json!([]), &json!([sub_key]))
    );
    assert_eq!(placed[&sub_key]["muted"], true);
    let sub_before = sub.typed().len();
    let rejoined = world
        .call(
            "assign_agents",
            json!({"manager": lead, "members": [sub_key]}),
        )
        .unwrap();
    assert_eq!(
        (&rejoined["members"], &rejoined["members_notified"]),
        (&json!([sub_key]), &json!([sub_key]))
    );
    let text = told(&sub, sub_before, |text| text.contains("you joined"));
    assert!(
        text.contains(&format!("team ({lead})")) && text.contains("never the owner"),
        "{text}"
    );
    assert_eq!(text.matches("Vendetta team change").count(), 1, "{text}");
    assert!(
        !text.contains("You are the manager for the"),
        "a briefed manager was briefed again"
    );
    let placed = world.agents();
    assert_eq!(
        (&placed[&sub_key]["managers"], &placed[&sub_key]["muted"]),
        (&json!([lead]), &json!(true))
    );
    // An agent that is no manager gets no such notice.
    let plain = world
        .call("release_agents", json!({"agents": [c.key()]}))
        .unwrap();
    assert_eq!(plain["members_notified"], json!([]));
    let back = world
        .call(
            "assign_agents",
            json!({"manager": lead, "members": [c.key()]}),
        )
        .unwrap();
    assert_eq!(back["members_notified"], json!([]));

    // A manager deletes a sub-manager only once its team is empty.
    let refusal = world
        .call_as(&manager, "delete_agent", json!({"agent": sub_key}))
        .unwrap();
    assert!(
        refusal["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("still has members"),
        "{refusal}"
    );
    let refusal = world
        .call_as(&manager, "delete_agent", json!({"agent": deep_key}))
        .unwrap();
    assert!(
        refusal["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("own team"),
        "{refusal}"
    );
    let gone = world
        .call_as(&sub, "delete_agent", json!({"agent": deep_key}))
        .unwrap();
    assert_eq!(gone["deleted"], true, "{gone}");
    wait("the deleted agent leaves the sub-manager's team", || {
        world.call("team", json!({"manager": sub_key})).unwrap()["members"] == json!([])
    });
    let gone = world
        .call_as(&manager, "delete_agent", json!({"agent": sub_key}))
        .unwrap();
    assert_eq!(
        (&gone["deleted"], &gone["agent"]),
        (&json!(true), &json!(sub_key)),
        "{gone}"
    );
    assert!(!world.agents().contains_key(&sub_key));
    let teams = world.call("teams", json!({})).unwrap()["teams"].clone();
    assert!(
        teams
            .as_array()
            .unwrap()
            .iter()
            .all(|team| team["manager"] != sub_key)
    );

    // An agent that manages no team becomes the manager of one it creates,
    // nested under its own manager.
    let made = create_as(&c, json!({})).unwrap();
    assert_eq!(made["muted"], true);
    let helper = world.created(&made);
    wait("the helper joins its creator's team", || {
        let placed = world.agents();
        placed[&helper.key()]["managers"] == json!([c.key()])
            && placed[&helper.key()]["muted"] == true
    });
    assert_eq!(world.agents()[&c.key()]["managers"], json!([lead]));
    drop(a);
}

#[test]
fn a_manager_with_no_request_is_named_from_its_first_prompt_and_an_exited_member_is_deleted() {
    let (world, work) = world();
    let (manager, _a, _c, _d) = led(&world, &work);
    let lead = manager.key();
    // The worker's watcher journals what the history observes.
    let _watching = world.events(&[Topic::History]);

    // A member whose process exited as the history observed it: that
    // observation read no start time and is the newest. It reads exited with
    // its process's whole identity, and its manager deletes it.
    let made = world
        .call_as(
            &manager,
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work"}),
        )
        .unwrap();
    let member = world.created(&made);
    let process = world.agents()[&member.key()]["process_key"].clone();
    // The history records it live.
    assert!(world.history().contains_key(&member.key()));
    member.kill();
    wait("the killed member leaves the listing", || {
        !world.agents().contains_key(&member.key())
    });
    let history = world.state().join("history");
    let observed = history.join(format!(
        "observed-fixture-{}-{}.json",
        member.pid, member.start
    ));
    assert!(observed.exists(), "{observed:?}");
    let records: Value = serde_json::from_slice(&std::fs::read(&observed).unwrap()).unwrap();
    let mut startless = records.as_array().unwrap().last().unwrap().clone();
    startless["process_start"] = json!("");
    let name = format!("history/observed-fixture-{}-.json", member.pid);
    world.write(&name, &json!([startless]));
    // The newest journal: written after the observed one, whatever the clock's grain.
    let observed_at = std::fs::metadata(&observed).unwrap().modified().unwrap();
    std::fs::File::options()
        .write(true)
        .open(world.state().join(&name))
        .unwrap()
        .set_modified(observed_at + std::time::Duration::from_secs(1))
        .unwrap();
    let mut found = Value::Null;
    wait("the exited member reads exited", || {
        found = world.call("team", json!({"manager": lead})).unwrap()["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["conversation_key"] == member.key() && m["exited"] == true)
            .cloned()
            .unwrap_or(Value::Null);
        !found.is_null()
    });
    assert_eq!(found["process_key"], process, "{found}");
    let gone = world
        .call_as(&manager, "delete_agent", json!({"agent": member.key()}))
        .unwrap();
    assert_eq!(gone["deleted"], true, "{gone}");
    wait("the exited member leaves the history", || {
        !world.history().contains_key(&member.key())
    });

    // No request: the brief names nothing, and the first prompt the owner sends does.
    let bare = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "manager": true}),
        )
        .unwrap();
    assert_eq!(bare["briefed"], true);
    let bare = world.created(&bare);
    told(&bare, 0, |text| {
        text.contains("You are the manager for the")
    });
    let found = || world.agents()[&bare.key()].clone();
    let title = found()["title"].clone();
    assert!(
        title != "Ship the release" && !title.as_str().unwrap().contains("OWNED"),
        "{title}"
    );
    let sent = world
        .call(
            "send_message",
            json!({"id": found()["id"], "text": "Plan the launch. Then report."}),
        )
        .unwrap();
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(found()["title"], "Plan the launch.");
    world
        .call(
            "send_message",
            json!({"id": found()["id"], "text": "Something else"}),
        )
        .unwrap();
    assert_eq!(found()["title"], "Plan the launch.");
}

/// A deferred manager waits for its caller to deliver the brief: with the
/// request, its photos, and once.
#[test]
fn a_deferred_managers_brief_goes_with_its_request_and_photos() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let (world, work) = world();
    let photos = json!([{"mime_type": "image/png", "data": PNG}]);
    let request = vendetta_media::with_documents(
        &[vendetta_media::document_entry(
            "Current document",
            Some("plan.txt"),
            None,
            Some("Ship the release"),
            "/tmp/plan.txt".as_ref(),
        )
        .unwrap()],
        "Ship the release",
    );
    let mut asked = json!({"provider": "fixture", "cwd": work, "project": "work",
        "manager": true, "task": request, "images": photos});
    refused(
        world.call("create_agent", asked.clone()),
        "A manager's photos go with a deferred brief",
    );
    asked["defer_prompt"] = json!(true);
    let receipt = world.call("create_agent", asked).unwrap();
    assert_eq!(receipt["manager"], true, "{receipt}");
    assert!(receipt["briefed"].is_null(), "{receipt}");
    let manager = world.created(&receipt);
    assert!(!manager.typed().contains("You are the manager"));
    let deliver = |text: &str| {
        let mut sent = Value::Null;
        wait("the manager takes it", || {
            sent = world
                .call(
                    "deliver_first",
                    json!({"agent": receipt["process_key"], "prompt": text, "images": photos,
                        "server_key": receipt["server_key"], "pane": receipt["pane"],
                        "brief": true, "wait_ms": 5_000}),
                )
                .unwrap();
            sent["outcome"] != "waiting"
        });
        assert_eq!(sent["outcome"], "sent", "{sent}");
    };
    deliver(&request);
    let brief = told(&manager, 0, |text| text.contains("Current message:"));
    for text in [
        "You are the manager for the work project",
        "The owner's request:",
    ] {
        assert!(brief.contains(text), "{text}: {brief}");
    }
    let line = vendetta_protocol::prompt_lines::Own::ManagerBrief.line();
    assert!(brief.trim_start().starts_with(line), "{brief}");
    // Named by its words, not the files with them.
    assert_eq!(world.agents()[&manager.key()]["title"], "Ship the release");
    // Briefed already, it takes the next as a plain message.
    deliver("Then report");
    let typed = told(&manager, brief.len(), |text| text.contains("Then report"));
    assert!(!typed.contains("You are the manager"), "{typed}");
}

/// Photos alone are a manager's request: it is told so, and waits for words
/// to be named by.
#[test]
fn a_managers_photos_alone_are_its_request() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let (world, work) = world();
    let photos = json!([{"mime_type": "image/png", "data": PNG}]);
    let receipt = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "manager": true,
                "images": photos, "defer_prompt": true}),
        )
        .unwrap();
    let manager = world.created(&receipt);
    let mut sent = Value::Null;
    wait("the manager takes it", || {
        sent = world
            .call(
                "deliver_first",
                json!({"agent": receipt["process_key"], "images": photos, "brief": true,
                    "server_key": receipt["server_key"], "pane": receipt["pane"],
                    "wait_ms": 5_000}),
            )
            .unwrap();
        sent["outcome"] != "waiting"
    });
    assert_eq!(sent["outcome"], "sent", "{sent}");
    let brief = told(&manager, 0, |text| text.contains("See the photos"));
    assert!(brief.contains("The owner's request:"), "{brief}");
    assert!(
        !brief.contains("then wait for the owner's request"),
        "{brief}"
    );
    let teams = vendetta_agents::agents::teams::current();
    assert!(teams.is_unnamed(&manager.key()));
}
