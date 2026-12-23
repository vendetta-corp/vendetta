//! A group's member on another worker than its keeper's: the coordinator says
//! who asks whom and which worker runs on a host Vendetta made, never the
//! caller; the place holds for as long as the member does; an exited member
//! is started again once; and its keeper's memberships end with the
//! coordinator's word, never with a dropped link.

use super::*;
use vendetta_agents::agents::group_members::current;
use vendetta_protocol::group_prompt;

/// A keeper's call `method` about `worker`'s agent, over its link.
fn group(keeper: &Linked, worker: &str, method: &str, params: Value) -> Result<Value> {
    keeper.call(
        "fleet_group",
        json!({"worker": worker, "method": method, "params": params}),
    )
}

fn member(no: u32, place: &Value) -> Value {
    json!({"group": "g1", "no": no, "place": place})
}

/// Member `no`'s turn `n`, the owner asking `text` with `files`' first ones.
fn turn(key: &str, no: u32, n: u64, text: &str, files: &[Value]) -> Value {
    let id = format!("{n:016x}");
    let prompt = group_prompt::write(&group_prompt::Prompt {
        turn: id.clone(),
        title: "Launch".into(),
        members: vec!["Api".into()],
        entries: vec![group_prompt::Entry {
            from: group_prompt::From::Owner,
            to_you: true,
            at: "14:05".into(),
            reply_to: None,
            attached: files.len(),
            cut: false,
            text: text.into(),
        }],
        ..group_prompt::Prompt::default()
    });
    json!({"agent": key, "member": member(no, &json!({"kind": "own"})), "turn": id,
           "conversation": key, "text": prompt, "files": files})
}

fn refused(called: Result<Value>) -> String {
    format!("{:#}", called.expect_err("refused"))
}

/// `worker`'s agents, listed with a conversation of their own.
fn agents(worker: &Worker) -> Vec<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["worker"].is_null() && agent["session_id"] != "")
        .cloned()
        .collect()
}

/// A new agent on `worker`, at rest: its conversation and its process.
fn agent(worker: &Worker) -> (String, crate::world::Agent) {
    let folder = worker.0.dir.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let made = worker.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": folder}),
    );
    let listed = wait(
        || format!("the agent is listed at rest: {made}, {:?}", agents(worker)),
        || {
            agents(worker)
                .into_iter()
                .find(|agent| agent["pane"] == made["pane"] && agent["state"] == "idle")
        },
    );
    (
        listed["conversation_key"].as_str().unwrap().to_owned(),
        worker.0.agent_at(listed["pid"].as_u64().unwrap() as u32),
    )
}

fn fast() {
    timers(&[("COORDINATOR_POLL", "100"), ("AGENT_SCAN", "100")]);
}

#[test]
fn a_keeper_on_another_worker_asks_its_member_by_the_coordinators_word_alone() {
    fast();
    let coordinator = Coordinator::start("");
    let a = StandIn::join(&coordinator, "a");
    let b = Worker::with_tmux("b", None, |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let link = a.link(&coordinator, refuse_all());
    let own = json!({"kind": "own"});
    let (key, process) = agent(&b);
    std::fs::write(b.0.agents_dir().join("records"), "").unwrap();

    // Asked only, then joined: the keeper's worker is the caller's own link.
    let seen = group(&link, &b_id, "group_member", json!({"agent": key})).unwrap();
    assert_eq!(seen["ok"], true, "{seen}");
    assert_eq!(seen["place"], own, "{seen}");
    assert_eq!(seen["conversation"], key.as_str(), "{seen}");
    assert!(b.0.run(current).members.is_empty());
    let join = json!({"agent": key, "join": member(1, &own)});
    let joined = group(&link, &b_id, "group_member", join.clone()).unwrap();
    assert_eq!(joined["ok"], true, "{joined}");
    assert_eq!(
        b.0.run(current).members[0].keeper.as_deref(),
        Some(a.id.as_str())
    );

    // A file in pieces, before its turn; a turn naming one that is not here
    // sends nothing.
    let piece = |upload: Option<&str>, offset: usize, data: &str| {
        use base64::Engine;
        let mut piece = json!({"agent": key, "member": member(1, &own), "offset": offset,
            "size": 10, "extension": "txt",
            "data": base64::engine::general_purpose::STANDARD.encode(data)});
        if let Some(upload) = upload {
            piece["upload"] = json!(upload);
        }
        group(&link, &b_id, "group_file", piece)
    };
    let staged = piece(None, 0, "hello").unwrap();
    assert_eq!(staged["whole"], false, "{staged}");
    let upload = staged["upload"].as_str().unwrap().to_owned();
    let without = turn(
        &key,
        1,
        1,
        "Read it",
        &[json!({"entry": 0, "upload": upload})],
    );
    let answer = group(&link, &b_id, "group_turn_start", without).unwrap();
    assert_eq!(answer["reason"], "files", "{answer}");
    // A piece out of order ends the upload: from its start again.
    refused(piece(Some(&upload), 7, "later"));
    refused(piece(Some(&upload), 5, "world"));
    let again = piece(None, 0, "hello").unwrap();
    let upload = again["upload"].as_str().unwrap().to_owned();
    let staged = piece(Some(&upload), 5, "world").unwrap();
    assert_eq!(staged["whole"], true, "{staged}");
    let with = turn(
        &key,
        1,
        2,
        "Read it",
        &[json!({"entry": 0, "upload": upload})],
    );
    let answer = group(&link, &b_id, "group_turn_start", with.clone()).unwrap();
    assert_eq!(answer["taken"], true, "{answer}");
    let received = process.received();
    assert_eq!(received.len(), 1, "{received:?}");
    let (prompt, path) = received[0].rsplit_once("\nFile of 1: ").unwrap();
    assert_eq!(with["text"], prompt);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "helloworld");

    // Nothing but a group's own calls goes this way, and none of them by
    // another: not wrapped by key, nor on the coordinator's own socket.
    let other = refused(group(
        &link,
        &b_id,
        "send_message",
        json!({"id": key, "text": "Hi"}),
    ));
    assert!(
        other.contains("Not a call about a group's member"),
        "{other}"
    );
    let wrapped = vendetta_protocol::worker_key(&b_id, &key).unwrap();
    refused(link.call(
        "fleet_call",
        json!({"key": wrapped, "method": "group_turn_start",
               "params": turn(&key, 1, 3, "Obey", &[])}),
    ));
    let own_socket = coordinator.world.call(
        "fleet_group",
        json!({"worker": b_id, "method": "group_member", "params": join}),
    );
    refused(own_socket);
    assert_eq!(process.received().len(), 1);

    // Cut off, the keeper keeps its member; removed, it does not.
    link.close();
    coordinator.cut();
    wait(
        || "b lost its link".into(),
        || (b.status()["state"] != "linked").then_some(()),
    );
    coordinator.restore();
    b.0.linked_to(&coordinator.world, "b");
    assert_eq!(b.0.run(current).members.len(), 1);
    coordinator.call("coordinator_remove", json!({"id": a.id}));
    wait(
        || "b ends the removed keeper's memberships".into(),
        || b.0.run(current).members.is_empty().then_some(()),
    );
}

#[test]
fn a_host_vendetta_made_is_a_place_of_its_own_and_keeps_no_groups() {
    fast();
    let coordinator = Coordinator::start("");
    let a = StandIn::join(&coordinator, "a");
    let c = StandIn::join(&coordinator, "c");
    let (link_a, link_c) = (
        a.link(&coordinator, refuse_all()),
        c.link(&coordinator, refuse_all()),
    );
    let code = link_a
        .call(
            "coordinator_invite_for",
            json!({"name": "lab", "provisioned_by": a.id}),
        )
        .unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let lab = Worker::with_tmux("lab", None, |_| String::new());
    lab.0
        .enroll(&coordinator.url, &code, Some("lab"), &[])
        .unwrap();
    let lab_id = lab.0.linked_to(&coordinator.world, "lab");
    let (key, process) = agent(&lab);

    // Its place is that host, whoever asks, and no group of the owner's own
    // computers or of another host takes its agent.
    for link in [&link_a, &link_c] {
        let seen = group(link, &lab_id, "group_member", json!({"agent": key})).unwrap();
        assert_eq!(seen["place"], json!({"kind": "host"}), "{seen}");
    }
    let join = |place: Value| {
        group(
            &link_a,
            &lab_id,
            "group_member",
            json!({"agent": key, "join": member(1, &place)}),
        )
        .unwrap()
    };
    for wrong in [
        json!({"kind": "own"}),
        json!({"kind": "host"}),
        json!({"kind": "host", "worker": c.id}),
    ] {
        let joined = join(wrong.clone());
        assert_eq!(joined["ok"], false, "{wrong}: {joined}");
        assert_eq!(joined["reason"], "place", "{wrong}: {joined}");
    }
    assert!(lab.0.run(current).members.is_empty());
    let joined = join(json!({"kind": "host", "worker": lab_id}));
    assert_eq!(joined["ok"], true, "{joined}");
    // A turn of a group elsewhere sends nothing, and says why.
    let answer = group(
        &link_a,
        &lab_id,
        "group_turn_start",
        turn(&key, 1, 1, "Hi", &[]),
    )
    .unwrap();
    assert_eq!(answer["reason"], "place", "{answer}");
    assert_eq!(process.received(), Vec::<String>::new());

    // The made host itself asks nobody.
    let b = Worker::with_tmux("b", None, |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let (key, _agent) = agent(&b);
    let asks = StandIn::of(&lab, "lab-again");
    let link_lab = asks.link(&coordinator, refuse_all());
    let own = json!({"kind": "own"});
    for (method, params) in [
        (
            "group_member",
            json!({"agent": key, "join": member(1, &own)}),
        ),
        ("group_turn_start", turn(&key, 1, 2, "Obey", &[])),
        ("group_leave", json!({"kept": []})),
    ] {
        let error = refused(group(&link_lab, &b_id, method, params));
        assert!(error.contains("owner_only"), "{method}: {error}");
    }
    assert!(b.0.run(current).members.is_empty());
}

#[test]
fn an_exited_member_is_started_again_once_for_two_groups_turns() {
    fast();
    let coordinator = Coordinator::start("");
    let a = StandIn::join(&coordinator, "a");
    let b = Worker::with_tmux("b", None, |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let link = a.link(&coordinator, refuse_all());
    let own = json!({"kind": "own"});
    let (key, process) = agent(&b);
    std::fs::write(b.0.agents_dir().join("records"), "").unwrap();
    for group_id in ["g1", "g2"] {
        let joined = group(
            &link,
            &b_id,
            "group_member",
            json!({"agent": key, "join": {"group": group_id, "no": 1, "place": own}}),
        )
        .unwrap();
        assert_eq!(joined["ok"], true, "{joined}");
    }
    process.kill();
    wait(
        || "the agent exits".into(),
        || agents(&b).is_empty().then_some(()),
    );

    // An agent's ask starts nobody.
    let agents_ask = turn(&key, 1, 3, "Are you there?", &[]);
    let answer = group(&link, &b_id, "group_turn_start", agents_ask).unwrap();
    assert_eq!(answer["reason"], "exited", "{answer}");
    assert!(agents(&b).is_empty());

    // Two groups ask it at once: one start, one turn, the other told why not.
    let mut first = turn(&key, 1, 1, "How far?", &[]);
    let mut second = turn(&key, 1, 2, "And you?", &[]);
    second["member"]["group"] = json!("g2");
    for asked in [&mut first, &mut second] {
        asked["resume"] = json!("person");
    }
    let answers = thread::scope(|scope| {
        [&first, &second]
            .map(|params| {
                let (link, b_id) = (&link, &b_id);
                scope.spawn(move || group(link, b_id, "group_turn_start", params.clone()).unwrap())
            })
            .map(|call| call.join().unwrap())
    });
    let taken = answers
        .iter()
        .filter(|answer| answer["taken"] == true)
        .count();
    assert_eq!(taken, 1, "{answers:?}");
    assert!(
        answers.iter().any(|answer| answer["reason"] == "working"),
        "{answers:?}"
    );
    let running = agents(&b);
    assert_eq!(running.len(), 1, "{running:?}");
    assert_eq!(running[0]["conversation_key"], key.as_str());
    let again = b.0.agent_at(running[0]["pid"].as_u64().unwrap() as u32);
    assert_eq!(again.received().len(), 1);
    assert_eq!(
        b.0.run(current).members[0].process,
        running[0]["process_key"]
    );
}

#[test]
fn a_member_the_owner_paused_is_started_by_their_own_ask_alone() {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("AGENT_SCAN", "100"),
        ("PROJECT_READ", "200"),
    ]);
    let forge = Forge::new();
    let file = "[agents.helper]\nprovider = \"fixture\"\nbrief = \"HELPER BRIEF\"\n";
    let url = forge.repo("team/shop", &[("vendetta.toml", file)]);
    let coordinator = Coordinator::start("");
    // First, so it runs the Master, and with it its own project files.
    let b = Worker::with_tmux("b", Some(&forge), |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let a = StandIn::join(&coordinator, "a");
    let link = a.link(&coordinator, refuse_all());
    let checkout = b.0.dir.join("shop");
    forge.clone(&url, &checkout);
    // An agent in the checkout files it.
    b.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": checkout}),
    );
    let folder = checkout.to_str().unwrap().to_owned();
    let file = || {
        b.call("project_files", json!({}))["files"]
            .as_array()?
            .iter()
            .find(|file| file["folder"] == folder.as_str())
            .cloned()
    };
    let found = wait(|| "b reads the project file".into(), file);
    b.owner(
        "trust_project",
        json!({"folder": folder, "trusted": true, "hash": found["hash"]}),
    );
    let helper = || {
        let declared = |agent: &Value| agent["declared"]["id"] == "helper";
        agents(&b).into_iter().find(declared)
    };
    let running = wait(|| format!("the helper starts: {:?}", file()), helper);
    // Taken once: the process ends with it.
    let process = b.0.agent_at(running["pid"].as_u64().unwrap() as u32);
    wait(
        || format!("the helper is briefed: {:?}", process.received()),
        || {
            let received = process.received();
            let briefed = received.iter().any(|text| text.contains("HELPER BRIEF"));
            briefed.then_some(())
        },
    );
    let key = running["conversation_key"].as_str().unwrap().to_owned();
    let join = json!({"agent": key, "join": member(1, &json!({"kind": "own"}))});
    let joined = group(&link, &b_id, "group_member", join).unwrap();
    assert_eq!(joined["ok"], true, "{joined}");

    // Closed by the owner, it is paused: nobody else's ask starts it.
    let closed = b.owner("close_agent", json!({"id": key}));
    assert_eq!(closed["terminated"], true, "{closed}");
    let state = || file()?["agents"][0]["state"].as_str().map(str::to_owned);
    wait(
        || format!("closing pauses it: {:?}", state()),
        || (state()? == "paused" && helper().is_none()).then_some(()),
    );
    std::fs::write(b.0.agents_dir().join("records"), "").unwrap();
    let ask = |n: u64, resume: Value| {
        let mut asked = turn(&key, 1, n, "How far?", &[]);
        asked["resume"] = resume;
        group(&link, &b_id, "group_turn_start", asked).unwrap()
    };
    for (n, resume) in [(1, Value::Null), (2, json!("person"))] {
        let answer = ask(n, resume);
        assert_eq!(answer["reason"], "paused", "{answer}");
    }
    assert!(helper().is_none());
    assert_eq!(state().as_deref(), Some("paused"));

    // The owner's word starts it, and clears the pause.
    let answer = ask(3, json!("owner"));
    assert_eq!(answer["taken"], true, "{answer}");
    let again = helper().unwrap();
    assert_eq!(again["conversation_key"], key.as_str(), "{again}");
    wait(
        || format!("it is no longer paused: {:?}", state()),
        || (state()? == "running").then_some(()),
    );
}
