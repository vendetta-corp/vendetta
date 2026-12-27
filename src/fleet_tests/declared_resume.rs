//! A project file's agent placed on another worker resumes its own
//! conversation there after it exits quiet past the week that worker's
//! history lists (or pushed out of its newest journals): A asks B for the
//! conversation by its key, through the coordinator, never judging it gone
//! from a listing that no longer holds it. Several of B's conversations
//! named in one `list_history` are each answered, and the pictures A drew for
//! its fleet stay but for those that are gone.

use super::*;

const ID: &str = "git:git.example.dev/team/shop";
const FILE: &str =
    "[agents.remote]\nprovider = \"fixture\"\non = { place = \"b\" }\nbrief = \"REMOTE BRIEF\"\n";

/// Its own agents.
fn agents(worker: &Worker) -> Vec<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["worker"].is_null())
        .cloned()
        .collect()
}

/// The file's declared agent `remote` in `folder`, as `worker` runs it.
fn remote(worker: &Worker, folder: &str) -> Value {
    worker.call("project_files", json!({}))["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["folder"] == folder)
        .flat_map(|file| file["agents"].as_array().cloned().unwrap_or_default())
        .find(|agent| agent["id"] == "remote")
        .unwrap_or(Value::Null)
}

/// B's own entries of conversation `key`, as its history gives them: by key
/// with `exact`, else from its listing.
fn history(worker: &Worker, key: &str, exact: bool) -> Vec<Value> {
    let params = if exact {
        json!({"conversation_key": key})
    } else {
        json!({"limit": 2000})
    };
    worker.call("list_history", params)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["conversation_key"] == key)
        .cloned()
        .collect()
}

#[test]
fn a_declared_agent_on_another_worker_resumes_its_conversation_after_a_quiet_week() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
        ("SANDBOX_GONE", "300"),
    ]);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("vendetta.toml", FILE)]);
    let coordinator = Coordinator::start("");
    let (a, b) = thread::scope(|scope| {
        let start = |name: &'static str| {
            let forge = &forge;
            scope.spawn(move || Worker::with_tmux(name, Some(forge), |_| String::new()))
        };
        let (a, b) = (start("a"), start("b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (a_checkout, b_checkout) = (a.0.dir.join("shop"), b.0.dir.join("shop"));
    forge.clone(&url, &a_checkout);
    forge.clone(&url, &b_checkout);
    // A first: it runs the Master, and so the project file.
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    // An agent in each worker's checkout files it, so b is a place of the project.
    for (worker, checkout) in [(&a, &a_checkout), (&b, &b_checkout)] {
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
    }
    wait(
        || "A offers place b".into(),
        || {
            a.call("list_projects", json!({}))["projects"]
                .as_array()?
                .iter()
                .find(|project| project["id"] == ID)?["places"]
                .as_array()?
                .iter()
                .any(|place| place["place"] == "b")
                .then_some(())
        },
    );

    // Trusted on A, the file's agent starts on B and takes its brief.
    let folder = a_checkout.to_str().unwrap().to_owned();
    let found = wait(
        || "A reads the project file".into(),
        || {
            a.call("project_files", json!({}))["files"]
                .as_array()?
                .iter()
                .find(|file| file["folder"] == folder.as_str())
                .cloned()
        },
    );
    a.owner(
        "trust_project",
        json!({"folder": folder, "trusted": true, "hash": found["hash"]}),
    );
    let bound = wait(
        || format!("A binds it: {}", remote(&a, &folder)),
        || {
            let remote = remote(&a, &folder);
            (remote["state"] == "running" && remote["place"] == "b")
                .then(|| remote["conversation_key"].as_str().map(str::to_owned))
                .flatten()
        },
    );
    assert!(bound.starts_with("vendetta:worker:"), "{bound}");
    // B's own agent of that conversation, once it has taken its brief.
    let (agent, running) = wait(
        || format!("the declared agent briefed on B: {:?}", agents(&b)),
        || {
            let agent = agents(&b).into_iter().find(|agent| {
                agent["conversation_key"]
                    .as_str()
                    .is_some_and(|key| bound.ends_with(&format!(":{key}")))
            })?;
            let running = b.0.agent_at(agent["pid"].as_u64()? as u32);
            running
                .received()
                .iter()
                .any(|text| text.contains("REMOTE BRIEF"))
                .then_some((agent, running))
        },
    );
    let inner = agent["conversation_key"].as_str().unwrap().to_owned();
    // Only A knows that its file declares it: nobody but the owner resumes it.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let refused =
        a.0.as_agent(&caller, "resume_agent", json!({"id": bound}))
            .unwrap_err();
    assert!(refused.to_string().starts_with("declared: "), "{refused:#}");
    // A third worker asks the others' project files.
    let c = Worker::start("c", "");
    c.join(&coordinator, "c");
    let caller = c.0.start_agent(&c.0.dir, "c-caller");
    wait(
        || "C lists it".into(),
        || {
            c.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == bound.as_str())
                .then_some(())
        },
    );
    let refused =
        c.0.as_agent(&caller, "resume_agent", json!({"id": bound}))
            .unwrap_err();
    assert!(refused.to_string().starts_with("declared: "), "{refused:#}");
    let closed =
        c.0.as_agent(&caller, "close_agent", json!({"id": bound}))
            .unwrap();
    assert_eq!(closed["rejected"], true, "{closed}");
    let quit = json!({"agent": bound, "prompt": "/exit", "wait_ms": 10});
    let quit = c.0.as_agent(&caller, "deliver_first", quit).unwrap();
    assert_eq!(quit["outcome"], "refused", "{quit}");
    // Nor by the terminal it is in, under a key nothing has, or with a picture.
    let (id, _) = vendetta_protocol::worker_identity(&bound).unwrap();
    let nobody = vendetta_protocol::conversation_key("b", "fixture", 1, "1", "nobody");
    let nobody = vendetta_protocol::worker_key(id, &nobody).unwrap();
    assert!(
        agent["pane"].as_str().is_some_and(|pane| !pane.is_empty()),
        "{agent}"
    );
    let quit = json!({"agent": nobody, "prompt": "/exit", "wait_ms": 1_000,
        "server_key": agent["server_key"], "pane": agent["pane"]});
    let quit = c.0.as_agent(&caller, "deliver_first", quit).unwrap();
    assert_eq!(quit["outcome"], "refused", "{quit}");
    let mut picture = super::reach::naming("send_image", &["id"], &bound);
    picture["text"] = json!("/exit");
    let quit = c.0.as_agent(&caller, "send_image", picture).unwrap();
    assert_eq!(quit["rejected"], true, "{quit}");
    let took = running.received();
    assert!(!took.iter().any(|text| text.contains("/exit")), "{took:?}");
    super::coordinator::leave(&c);
    drop(c);
    // B's other agent, the one that filed the project, with its own record.
    let other = wait(
        || format!("B's other agent recorded: {:?}", agents(&b)),
        || {
            let key = agents(&b).into_iter().find_map(|agent| {
                agent["conversation_key"]
                    .as_str()
                    .filter(|key| !key.is_empty() && *key != inner)
                    .map(str::to_owned)
            })?;
            (!history(&b, &key, true).is_empty()).then_some(key)
        },
    );

    // The coordinator down, it exits on B and goes quiet past the week.
    coordinator.cut();
    wait(
        || "A sees the coordinator go".into(),
        || (a.status()["state"] == "unreachable").then_some(()),
    );
    running.kill();
    wait(
        || "B records it exited".into(),
        || {
            history(&b, &inner, true)
                .iter()
                .any(|entry| entry["exited"] == true)
                .then_some(())
        },
    );
    let journals = b.0.run(vendetta_agents::agents::history::directory);
    let week = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
    for file in std::fs::read_dir(&journals).unwrap().flatten() {
        std::fs::File::options()
            .write(true)
            .open(file.path())
            .unwrap()
            .set_modified(week)
            .unwrap();
    }
    // The folder changed, so no listing of it before is reused.
    let touched = journals.join("touched");
    std::fs::write(&touched, "").unwrap();
    std::fs::remove_file(&touched).unwrap();
    assert!(
        history(&b, &inner, false).is_empty(),
        "B's listing still holds the quiet conversation"
    );
    assert!(!history(&b, &inner, true).is_empty(), "B lost its record");

    // Linked again, A resumes it on B, in its own conversation.
    coordinator.restore();
    wait(
        || format!("A resumes it on B: {}", remote(&a, &folder)),
        || {
            let state = remote(&a, &folder)["state"].clone();
            assert!(
                !state.as_str().unwrap_or_default().starts_with("failed"),
                "its conversation was judged gone: {}",
                remote(&a, &folder)
            );
            agents(&b)
                .iter()
                .any(|now| {
                    now["conversation_key"] == inner.as_str()
                        && now["process_key"] != agent["process_key"]
                })
                .then_some(())
        },
    );
    wait(
        || format!("A reads it running: {}", remote(&a, &folder)),
        || {
            let remote = remote(&a, &folder);
            (remote["state"] == "running" && remote["conversation_key"] == bound.as_str())
                .then_some(())
        },
    );

    // Both of B's conversations named in one read are each answered.
    let (id, _) = vendetta_protocol::worker_identity(&bound).unwrap();
    let both = [
        bound.clone(),
        vendetta_protocol::worker_key(id, &other).unwrap(),
    ];
    let listing = a.call("list_history", json!({"conversation_keys": both}));
    for key in &both {
        assert!(
            listing["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["conversation_key"] == key.as_str()),
            "{key} not answered: {listing}"
        );
    }

    // Pictures A drew for conversations of its fleet: B's stay but for the one
    // it does not have, and one of a worker that is in no fleet goes.
    // One its process left there is recorded alone.
    let left = vendetta_protocol::worker_key(id, &b.0.left_for(&other)).unwrap();
    let listing = a.call("list_history", json!({"conversation_keys": [left]}));
    assert_eq!(listing["entries"], json!([]), "{listing}");
    assert_eq!(
        listing["recorded"],
        json!([{"conversation_key": left}]),
        "{listing}"
    );
    let made_up = vendetta_protocol::conversation_key("b", "fixture", 1, "1", "made-up");
    let of = |worker: &str| vendetta_protocol::worker_key(worker, &made_up).unwrap();
    let keys = [
        both[0].clone(),
        both[1].clone(),
        left.clone(),
        of(id),
        of("00112233aabbccdd"),
        made_up.clone(),
    ];
    let listed = || -> Vec<Value> {
        keys.iter()
            .map(|key| json!({"conversation_key": key, "project_id": ID}))
            .collect()
    };
    a.0.run(|| {
        use vendetta_agents::agents::pictures;
        pictures::set_drawing(true);
        pictures::mark(&mut listed());
        pictures::targets("v1").unwrap();
        for (salt, key) in keys.iter().enumerate() {
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x40\0\0\0\x40".to_vec();
            png.extend([8, 6, 0, 0, 0, salt as u8, 0, 0, 0, 0]);
            pictures::report(key, "v1", &png).unwrap();
        }
        let terminals =
            vendetta_agents::terminals::terminal::open(Some(a.tmux_socket().to_owned())).unwrap();
        let mut control = crate::control::methods::Control::new(terminals);
        let sweep = pictures::due_sweep().unwrap();
        crate::worker::fleet::sweep_pictures(&mut control, sweep);
        let mut left = listed();
        pictures::mark(&mut left);
        let drawn: Vec<bool> = left
            .iter()
            .map(|entry| !entry["picture"].is_null())
            .collect();
        assert_eq!(drawn, [true, true, true, false, false, false], "{left:?}");
    });

    // B leaves, the only other worker: it may join again with all of them, so
    // none is gone. The owner removes it: it holds none any more. Then A leaves,
    // and has no fleet.
    let held = || {
        a.0.run(|| {
            let terminals =
                vendetta_agents::terminals::terminal::open(Some(a.tmux_socket().to_owned()))
                    .unwrap();
            let mut control = crate::control::methods::Control::new(terminals);
            let live = crate::worker::fleet::live_agents(&mut control);
            crate::worker::fleet::held(&mut control, &live, &both)
        })
    };
    let kept = held().unwrap();
    assert!(both.iter().all(|key| kept.contains(key)), "{kept:?}");
    super::coordinator::leave(&b);
    wait(
        || "nothing is known of them".into(),
        || {
            let kept = held();
            assert!(
                kept.as_ref().is_none_or(|kept| !kept.is_empty()),
                "gone, though B only left"
            );
            kept.is_none().then_some(())
        },
    );
    assert_eq!(b.join(&coordinator, "b"), id);
    wait(
        || "B has them again".into(),
        || {
            both.iter()
                .all(|key| held().is_some_and(|kept| kept.contains(key)))
                .then_some(())
        },
    );

    // Its conversation deleted there while the coordinator is down, the declared
    // agent starts in one of its own, and only the one before counts as deleted,
    // for every app's chat of it.
    let running = agents(&b)
        .into_iter()
        .find(|agent| agent["conversation_key"] == inner.as_str())
        .unwrap();
    coordinator.cut();
    wait(
        || "A sees the coordinator go again".into(),
        || (a.status()["state"] == "unreachable").then_some(()),
    );
    b.0.agent_at(running["pid"].as_u64().unwrap() as u32).kill();
    wait(
        || "B records it exited again".into(),
        || {
            history(&b, &inner, true)
                .iter()
                .any(|entry| entry["exited"] == true)
                .then_some(())
        },
    );
    let done = b.owner("delete_agent", json!({"agent": inner, "exited": true}));
    assert_eq!(done["deleted"], true, "{done}");
    coordinator.restore();
    // Only the owner starts a fresh one in place of a conversation that is gone.
    let start = || a.owner("start_declared", json!({"folder": folder, "id": "remote"}));
    wait(
        || "A is linked again".into(),
        || (a.status()["state"] == "linked").then_some(()),
    );
    start();
    wait(
        || format!("A finds it gone: {}", remote(&a, &folder)),
        || (remote(&a, &folder)["state"] == "failed").then_some(()),
    );
    start();
    let fresh = wait(
        || format!("A starts it afresh on B: {}", remote(&a, &folder)),
        || {
            let remote = remote(&a, &folder);
            let key = remote["conversation_key"].as_str()?.to_owned();
            (remote["state"] == "running" && key != bound).then_some(key)
        },
    );
    let listing = a.call("list_history", json!({"conversation_keys": [bound, fresh]}));
    assert_eq!(
        listing["deleted"],
        json!([{"conversation_key": bound}]),
        "{listing}"
    );
    wait(
        || "A lists the fresh one".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == fresh.as_str())
                .then_some(())
        },
    );

    coordinator.call("coordinator_remove", json!({"id": id}));
    let gone = || {
        wait(
            || "they are gone".into(),
            || held()?.is_empty().then_some(()),
        );
    };
    gone();
    super::coordinator::leave(&a);
    gone();
}
