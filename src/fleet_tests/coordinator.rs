//! A coordinator and its workers end to end (once `tests/coordinator.py`):
//! a config holding another section refused, invite and join, each worker's
//! link and the Master's worker, what each side keeps, another worker's
//! agents listed, prompted, renamed, stopped and started through the
//! coordinator, a project only one worker has, leave and rejoin as the same
//! worker, a worker gone unreachable, a removed worker's token refused, and
//! a worker with no `[coordinator]` table that never dials.

use super::*;
use std::os::unix::fs::PermissionsExt;

fn private(path: &std::path::Path) -> bool {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777 == 0o600
}

/// Its workers by name, as the coordinator lists them.
fn listed(coordinator: &Coordinator) -> std::collections::HashMap<String, Value> {
    coordinator.call("list_workers", json!({}))["workers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|worker| (worker["name"].as_str().unwrap().to_owned(), worker.clone()))
        .collect()
}

fn agents(worker: &Worker) -> Vec<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .clone()
}

/// `worker`'s agents of the worker with id `of`, as it lists them.
fn agents_of(worker: &Worker, of: &str) -> Vec<Value> {
    agents(worker)
        .into_iter()
        .filter(|agent| agent["worker"]["id"] == of)
        .collect()
}

fn linked(worker: &Worker) -> Option<Value> {
    Some(worker.status()).filter(|status| status["state"] == "linked")
}

pub(super) fn leave(worker: &Worker) {
    worker
        .0
        .run(|| crate::worker::coordinator::leave(Some(worker.0.config().to_owned()), false))
        .unwrap();
}

fn enrollment(worker: &Worker) -> Value {
    let path = worker.state().join("coordinator/enrollment.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_coordinator_links_its_workers_and_reaches_one_from_another() {
    timers(&[("COORDINATOR_POLL", "200")]);

    // A config holding another section is refused.
    let (_refused_dir, refused) = crate::world::worker::folders("refused");
    let config = refused.run(vendetta_base::settings::coordinator_file::config_path);
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        "[coordinator]\nlisten = \"127.0.0.1:0\"\n[master]\nenabled = true\n",
    )
    .unwrap();
    let error = refused
        .run(|| vendetta_instance::spawn(serve::serve))
        .join()
        .unwrap()
        .unwrap_err();
    assert!(format!("{error:#}").contains("master"), "{error:#}");

    let coordinator = Coordinator::start("");
    assert_eq!(
        coordinator.call("list_workers", json!({})),
        json!({"workers": []})
    );
    let error = coordinator
        .world
        .call("list_agents", json!({}))
        .unwrap_err();
    assert!(format!("{error:#}").contains("coordinator"), "{error:#}");

    // A and B join; N has no table and never dials. B launches into a
    // terminal that starts, under a terminal of its own as a window gives
    // it, B's fixture agent: named once B made it.
    let launching = vendetta_layers_testing::tempdir().unwrap();
    let (terminal, fixture) = (
        launching.path().join("terminal"),
        launching.path().join("fixture"),
    );
    // Each system's `script` gives a command a terminal in its own way.
    let script = match cfg!(target_os = "macos") {
        true => "script -q /dev/null \"$@\"",
        false => "setsid script -qec \"$*\" /dev/null",
    };
    for (script, text) in [
        (
            &terminal,
            format!("#!/bin/sh\ncd \"$2\" && shift 3 && {script} </dev/null >/dev/null 2>&1 &\n"),
        ),
        (
            &fixture,
            format!(
                "#!/bin/sh\nexec \"$(cat '{}.path')\" \"$@\"\n",
                fixture.display()
            ),
        ),
    ] {
        std::fs::write(script, text).unwrap();
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let b_config = format!(
        "icons = \"text\"\n[harnesses.fixture]\ncommand = [{fixture:?}]\n\
         [launch]\nwindow = [{terminal:?}, \"--directory\", \"{{cwd}}\", \"--\"]\n"
    );
    let (a, b, n) = thread::scope(|scope| {
        let start =
            |name: &'static str, config: String| scope.spawn(move || Worker::start(name, &config));
        let plain = || "icons = \"text\"\n".to_owned();
        let (a, b, n) = (
            start("a", plain()),
            start("b", b_config),
            start("n", plain()),
        );
        (a.join().unwrap(), b.join().unwrap(), n.join().unwrap())
    });
    std::fs::write(
        fixture.with_extension("path"),
        b.0.launcher(false).as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    for worker in [&a, &n] {
        assert_eq!(worker.status(), json!({"state": "off", "leases": []}));
    }

    // B dials through a relay of its own, cut when B is gone: its link
    // ends as a killed process's would, which a stopped loop's does not.
    let url = coordinator.url.clone();
    let b_relay = Relay::start(
        coordinator
            .direct
            .trim_start_matches("http://")
            .parse()
            .unwrap(),
    );
    let b_url = format!("http://{}", b_relay.address);
    let mut ids = std::collections::HashMap::new();
    for (name, worker, url) in [("a", &a, &url), ("b", &b, &b_url)] {
        let code = coordinator.invite(name);
        worker.0.enroll(url, &code, Some(name), &["test"]).unwrap();
        let again = n.0.enroll(url, &code, None, &[]).unwrap_err();
        assert!(
            format!("{again:#}").to_lowercase().contains("invite"),
            "{again:#}"
        );
        ids.insert(
            name,
            enrollment(worker)["worker_id"].as_str().unwrap().to_owned(),
        );
    }
    for (name, worker, url) in [("a", &a, &url), ("b", &b, &b_url)] {
        let status = wait(|| format!("{name} links"), || linked(worker));
        assert_eq!(status["url"], url.as_str(), "{status}");
        assert_eq!(status["worker_id"], ids[name].as_str(), "{status}");
        assert!(status["since_ms"].as_u64() > Some(0), "{status}");
    }
    let both = wait(
        || format!("both linked: {:?}", listed(&coordinator)),
        || {
            let now = listed(&coordinator);
            ["a", "b"]
                .iter()
                .all(|name| {
                    now.get(*name)
                        .is_some_and(|worker| worker["state"] == "linked")
                })
                .then_some(now)
        },
    );
    for name in ["a", "b"] {
        let worker = &both[name];
        assert_eq!(worker["id"], ids[name].as_str(), "{worker}");
        assert_eq!(worker["version"], env!("CARGO_PKG_VERSION"), "{worker}");
        assert_eq!(worker["build"], both["a"]["build"], "{worker}");
        assert!(
            worker["build"]
                .as_str()
                .is_some_and(|build| !build.is_empty()),
            "{worker}"
        );
        assert_eq!(worker["outdated"], false, "{worker}");
        assert_eq!(worker["tags"], json!(["test"]), "{worker}");
        assert!(
            ["linux", "macos"].contains(&worker["os"].as_str().unwrap()),
            "{worker}"
        );
    }

    // Each worker's link, and the Master's worker: A, enrolled first.
    let told = wait(
        || "B told the Master's worker".into(),
        || Some(b.status()).filter(|status| !status["master"].is_null()),
    );
    assert_eq!(
        told["master"],
        json!({"id": ids["a"], "name": "a"}),
        "{told}"
    );
    assert_eq!(told["worker_id"], ids["b"].as_str(), "{told}");

    // Keys and the enrollment private; only a digest of the token kept.
    let keys = a.state().join("coordinator");
    for file in ["identity.pk8", "seal.key", "enrollment.json"] {
        assert!(private(&keys.join(file)), "{file}");
    }
    let token = enrollment(&a)["token"].as_str().unwrap().to_owned();
    let registry = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("workers.json");
    assert!(private(&registry));
    assert!(!std::fs::read_to_string(&registry).unwrap().contains(&token));
    assert!(
        std::fs::read_to_string(a.0.config())
            .unwrap()
            .contains("[coordinator]")
    );

    // An agent on B, seen and reached from A through the coordinator.
    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let agent = b.0.start_agent(&project, "fleet-one");
    let own = wait(
        || "B lists its agent".into(),
        || {
            agents(&b)
                .into_iter()
                .find(|listed| listed["pid"] == agent.pid)
        },
    );
    assert!(
        !own["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:")
    );
    let from_a = || {
        // It may be listed before it reported its conversation.
        agents_of(&a, &ids["b"])
            .into_iter()
            .find(|listed| listed["worker"]["pid"] == agent.pid && listed["session_id"] != "")
    };
    let seen = wait(|| format!("A sees B's agent: {:?}", agents(&a)), from_a);
    assert!(
        seen["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:"),
        "{seen}"
    );
    assert_eq!(seen["worker"]["name"], "b", "{seen}");
    // Nothing of it reads as A's own: B's pid and pane are B's, under worker.
    assert_eq!(seen["pid"], 0, "{seen}");
    assert_eq!(seen["pane"], "", "{seen}");
    assert_eq!(seen["session_id"], own["session_id"], "{seen}");
    assert_ne!(seen["id"], own["id"], "{seen}");
    assert!(
        agents(&b).iter().all(|listed| !listed["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:")),
        "B re-exported the fleet"
    );
    let sent = a.call("send_message", json!({"id": seen["id"], "text": "from A"}));
    assert_eq!(sent["id"], seen["id"], "{sent}");
    wait(
        || "the prompt reaches B's agent".into(),
        || {
            agent
                .received()
                .contains(&"from A".to_owned())
                .then_some(())
        },
    );
    // One of the worker's own lines goes quoted, on another worker too.
    let line = vendetta_protocol::prompt_lines::TEAM_UPDATE;
    a.call("send_message", json!({"id": seen["id"], "text": line}));
    wait(
        || format!("the line reaches B's agent quoted: {:?}", agent.received()),
        || {
            agent
                .received()
                .contains(&format!("> {line}"))
                .then_some(())
        },
    );
    // A photo for B's agent goes through the coordinator as bytes: B's agent
    // takes it natively here; one with no native images gets a file B writes.
    let png = {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 0, 0, 255]).unwrap();
        writer.finish().unwrap();
        bytes
    };
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    let sent = a.call(
        "send_image",
        json!({"id": seen["id"], "text": format!("photo from A\n{line}"),
            "images": [{"mime_type": "image/png", "data": data}]}),
    );
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(sent["id"], seen["id"], "{sent}");
    let photos = wait(
        || "the photo reaches B's agent".into(),
        || {
            let photos = agent.photos();
            (!photos.is_empty()).then_some(photos)
        },
    );
    assert_eq!(photos[0]["data"], data.as_str(), "{photos:?}");
    assert!(
        agent.received().contains(&format!("photo from A\n{line}")),
        "{:?}",
        agent.received()
    );
    // An image file of B's agent, read on B for the owner on A (`/photo PATH`).
    let shot = project.join("shot.png");
    std::fs::write(&shot, &png).unwrap();
    let path = shot.display().to_string();
    // Each of the owner's calls has a connection of its own, which finds the
    // agent by its conversation and knows it by its own handle.
    let id = &seen["conversation_key"];
    let as_listed_on_a = |answer: &Value| {
        let handle = answer["id"].as_str().unwrap_or_default();
        assert!(handle.starts_with("worker-"), "{answer}");
    };
    // A caller that is not the owner reads nothing of B's disk.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    // Its photo and its first message there are an agent's, not the owner's.
    let photo = format!("{}photo]", vendetta_protocol::prompt_lines::COMMAND_MODE);
    let first = format!("{}first]", vendetta_protocol::prompt_lines::COMMAND_MODE);
    a.0.as_agent(
        &caller,
        "send_image",
        json!({"id": seen["conversation_key"], "text": photo,
            "images": [{"mime_type": "image/png", "data": data}]}),
    )
    .unwrap();
    a.0.as_agent(
        &caller,
        "deliver_first",
        json!({"agent": seen["process_key"], "prompt": first, "wait_ms": 10_000}),
    )
    .unwrap();
    wait(
        || format!("both reach B's agent quoted: {:?}", agent.received()),
        || {
            let received = agent.received();
            [&photo, &first]
                .iter()
                .all(|text| received.contains(&format!("> {text}")))
                .then_some(())
        },
    );
    let refused =
        a.0.as_agent(
            &caller,
            "read_agent_file_image",
            json!({"id": id, "path": path}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    let read = a.owner("read_agent_file_image", json!({"id": id, "path": path}));
    as_listed_on_a(&read);
    assert_eq!(read["image"]["data"], data.as_str(), "{read}");
    // A page of B's pages folder, for the owner on A alone.
    let pages =
        b.0.instance
            .run(vendetta_protocol_rt::state_directory)
            .join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(pages.join("plan.html"), "<title>Plan</title>").unwrap();
    let page = json!({"page": "plan", "at": "b"});
    let refused =
        a.0.as_agent(&caller, "read_page", page.clone())
            .unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    let plan = base64::engine::general_purpose::STANDARD.encode("<title>Plan</title>");
    assert_eq!(
        a.owner("read_page", page.clone()),
        json!({"page": "plan", "data": plan})
    );
    let missing = a
        .try_owner("read_page", json!({"page": "no-such", "at": "b"}))
        .unwrap_err();
    assert!(
        format!("{missing:#}").contains("No page no-such"),
        "{missing:#}"
    );
    // What the page saved is read and saved beside it on B, by the owner alone.
    let state = pages.join("plan.state.json");
    let save = json!({"page": "plan", "at": "b", "state": {"done": 1}});
    for (method, args) in [("page_state", &page), ("save_page_state", &save)] {
        let refused = a.0.as_agent(&caller, method, args.clone()).unwrap_err();
        assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    }
    assert!(!state.exists());
    let unsaved = a.owner("page_state", page.clone());
    assert_eq!(unsaved["state"], Value::Null, "{unsaved}");
    assert_eq!(a.owner("save_page_state", save), json!({"page": "plan"}));
    let kept: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert_eq!(kept, json!({"done": 1}));
    let read = a.owner("page_state", page.clone());
    assert_eq!(read["state"], json!({"done": 1}), "{read}");
    let again = json!({"page": "plan", "at": "b", "etag": read["etag"]});
    let same = a.owner("page_state", again.clone());
    assert_eq!(
        (&same["unchanged"], &same["state"]),
        (&json!(true), &Value::Null)
    );
    // B's agent writes it too.
    std::fs::write(&state, "{\"done\": 22}").unwrap();
    assert_eq!(a.owner("page_state", again)["state"], json!({"done": 22}));
    // A linked document on B's disk, read in pieces for the owner on A.
    let doc = project.join("protocol.md");
    let doc_bytes = b"# Fleet Protocol\n";
    std::fs::write(&doc, doc_bytes).unwrap();
    let doc_path = doc.display().to_string();
    let big = project.join("big.md");
    let big_bytes = vec![b'a'; vendetta_protocol::rpc::people::MAX_STAGED_PIECE + 64];
    std::fs::write(&big, &big_bytes).unwrap();
    let big_path = big.display().to_string();
    let missing_path = project.join("missing.md").display().to_string();
    let bad = project.join("secret.pdf");
    std::fs::write(&bad, b"\x7fELF\x02\x01\x01\x00not-a-pdf").unwrap();
    let bad_path = bad.display().to_string();
    let ssh_dir = b.0.dir.join(".ssh");
    std::fs::create_dir_all(&ssh_dir).unwrap();
    let unlinked = ssh_dir.join("id_ed25519");
    std::fs::write(&unlinked, b"fixture-private-key-material\n").unwrap();
    let unlinked_path = unlinked.display().to_string();
    let cursor = a.owner("prepare_agent_messages", json!({"id": id}))["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt_text = format!("Check [ssh](file://{unlinked_path}).");
    let prompt_anchor = vendetta_protocol::reference::reply_anchor(&prompt_text);
    b.0.prompt_record(&agent, &prompt_text);
    let reply_text = format!(
        "Read [protocol](file://{doc_path}), [big](file://{big_path}), [bad](file://{bad_path}), and [missing](file://{missing_path})."
    );
    b.0.reply(&agent, &reply_text);
    let anchor = vendetta_protocol::reference::reply_anchor(&reply_text);
    let refused =
        a.0.as_agent(
            &caller,
            "read_agent_file",
            json!({"id": id, "anchor": &anchor, "path": doc_path}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    let piece = a.owner(
        "read_agent_file",
        json!({"id": id, "anchor": &anchor, "path": doc_path, "offset": 0}),
    );
    as_listed_on_a(&piece);
    assert_eq!(piece["size"], doc_bytes.len() as u64, "{piece}");
    assert_eq!(
        piece["data"],
        base64::engine::general_purpose::STANDARD.encode(doc_bytes),
        "{piece}"
    );
    assert!(piece["refusal"].is_null(), "{piece}");
    // Multi-piece transfer across the coordinator reads past 4 MiB consistently.
    let part0 = a.owner(
        "read_agent_file",
        json!({"id": id, "anchor": &anchor, "cursor": &cursor, "path": big_path, "offset": 0}),
    );
    assert!(part0["refusal"].is_null(), "{part0}");
    let part1 = a.owner(
        "read_agent_file",
        json!({
            "id": id,
            "anchor": &anchor,
            "cursor": &cursor,
            "path": big_path,
            "offset": vendetta_protocol::rpc::people::MAX_STAGED_PIECE as u64,
            "stamp": part0["stamp"],
        }),
    );
    assert!(part1["refusal"].is_null(), "{part1}");
    let mut reassembled = base64::engine::general_purpose::STANDARD
        .decode(part0["data"].as_str().unwrap())
        .unwrap();
    reassembled.extend(
        base64::engine::general_purpose::STANDARD
            .decode(part1["data"].as_str().unwrap())
            .unwrap(),
    );
    assert_eq!(reassembled, big_bytes);
    // Parent/dot segments in requested path are refused before opening.
    let dotdot_err = a
        .try_owner(
            "read_agent_file",
            json!({"id": id, "anchor": &anchor, "path": format!("{}/sub/../protocol.md", project.display()), "offset": 0}),
        )
        .unwrap_err();
    assert!(
        format!("{dotdot_err:#}").contains("without . or .."),
        "{dotdot_err:#}"
    );
    // Prompt links cannot be anchored by either cursor lookup or history fallback.
    for extra in [Some(cursor.as_str()), None] {
        let mut req =
            json!({"id": id, "anchor": &prompt_anchor, "path": unlinked_path, "offset": 0});
        if let Some(c) = extra {
            req["cursor"] = json!(c);
        }
        let prompt_err = a.try_owner("read_agent_file", req).unwrap_err();
        assert!(
            format!("{prompt_err:#}").contains("not_linked"),
            "{extra:?}: {prompt_err:#}"
        );
    }
    let unlinked_err = a
        .try_owner(
            "read_agent_file",
            json!({"id": id, "anchor": &anchor, "path": unlinked_path, "offset": 0}),
        )
        .unwrap_err();
    assert!(
        format!("{unlinked_err:#}").contains("not_linked"),
        "{unlinked_err:#}"
    );
    let wrong_type = a.owner(
        "read_agent_file",
        json!({"id": id, "anchor": &anchor, "path": bad_path, "offset": 0}),
    );
    assert_eq!(wrong_type["refusal"], "unsupported_file", "{wrong_type}");
    assert_eq!(wrong_type["data"], "", "{wrong_type}");
    let missing = a.owner(
        "read_agent_file",
        json!({"id": id, "anchor": &anchor, "path": missing_path, "offset": 0}),
    );
    assert_eq!(missing["refusal"], "unreadable", "{missing}");
    // A document for B's agent, written on B in two pieces for the owner on A.
    let first = a.owner(
        "stage_agent_file",
        json!({"id": id, "offset": 0, "size": 6, "data": base64::engine::general_purpose::STANDARD.encode(b"abc"), "extension": "pdf"}),
    );
    assert!(first["path"].is_null(), "{first}");
    let last = a.owner(
        "stage_agent_file",
        json!({"id": id, "upload": first["upload"], "offset": 3, "size": 6,
            "data": base64::engine::general_purpose::STANDARD.encode(b"def"), "extension": "pdf"}),
    );
    let staged = std::path::PathBuf::from(last["path"].as_str().unwrap());
    assert!(
        staged.starts_with(b.state()),
        "{} not on B",
        staged.display()
    );
    assert_eq!(std::fs::read(&staged).unwrap(), b"abcdef");
    // Not for a caller that is not the owner.
    let refused =
        a.0.as_agent(
            &caller,
            "stage_agent_file",
            json!({"id": id, "offset": 0, "size": 1, "data": "YQ==", "extension": "pdf"}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    drop(caller);
    let renamed = a.call(
        "rename_agent",
        json!({"id": seen["id"], "name": "Named from A"}),
    );
    assert!(
        renamed["conversation_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:"),
        "{renamed}"
    );
    wait(
        || "the rename reaches B".into(),
        || {
            agents(&b)
                .iter()
                .any(|listed| listed["title"] == "Named from A")
                .then_some(())
        },
    );
    let history = a.call("list_history", json!({}));
    assert!(
        history["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["worker"]["id"] == ids["b"].as_str()),
        "{history}"
    );

    // A second agent on B, stopped from A.
    let second = b.0.start_agent(&project, "fleet-two");
    let target = wait(
        || "A sees B's second agent".into(),
        || {
            agents_of(&a, &ids["b"])
                .into_iter()
                .find(|listed| listed["worker"]["pid"] == second.pid && listed["session_id"] != "")
        },
    );
    let stopped = a.call("close_agent", json!({"id": target["id"]}));
    assert_eq!(stopped["id"], target["id"], "{stopped}");
    assert_eq!(stopped["terminated"], true, "{stopped}");
    wait(
        || {
            format!(
                "the stop ends B's agent: {}",
                std::fs::read_to_string(format!("/proc/{}/status", second.pid))
                    .unwrap_or_default()
                    .lines()
                    .filter(|line| ["State", "PPid", "Sig"]
                        .iter()
                        .any(|name| line.starts_with(name)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
        || (!second.alive()).then_some(()),
    );

    // Deleted from A, exited and managing an empty team: B deletes it, so
    // neither lists it again and its team is gone everywhere.
    let conversation = target["conversation_key"].as_str().unwrap().to_owned();
    assert!(conversation.starts_with("vendetta:worker:"), "{target}");
    let own_conversation = vendetta_protocol::worker_identity(&conversation)
        .unwrap()
        .1
        .to_owned();
    // B's own team, as B's agents make theirs: only B drops it.
    let member = own["conversation_key"].as_str().unwrap().to_owned();
    b.owner(
        "assign_agents",
        json!({"manager": own_conversation, "members": [member]}),
    );
    b.owner(
        "release_agents",
        json!({"manager": own_conversation, "agents": [member]}),
    );
    wait(
        || "A hears of B's manager".into(),
        || {
            a.0.run(|| vendetta_agents::agents::teams::current().is_manager(&conversation))
                .then_some(())
        },
    );
    let history_has = |worker: &Worker, key: &str| {
        worker.call("list_history", json!({}))["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["conversation_key"] == key)
    };
    wait(
        || "A lists B's exited agent".into(),
        || history_has(&a, &conversation).then_some(()),
    );
    let deleted = a.owner("delete_agent", json!({"agent": conversation}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert_eq!(deleted["agent"], conversation.as_str(), "{deleted}");
    assert!(!history_has(&b, &own_conversation), "B still lists it");
    assert!(!history_has(&a, &conversation), "A still lists it");
    // A live idle one: B stops it first.
    let first = seen["conversation_key"].as_str().unwrap().to_owned();
    let deleted = a.owner("delete_agent", json!({"agent": first}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert!(!agent.alive(), "B's agent still runs");
    wait(
        || "A no longer lists B's first agent".into(),
        || {
            (!agents_of(&a, &ids["b"])
                .iter()
                .any(|listed| listed["conversation_key"] == first.as_str()))
            .then_some(())
        },
    );
    wait(
        || "its team is gone on A".into(),
        || {
            (!a.0
                .run(|| vendetta_agents::agents::teams::current().is_manager(&conversation)))
            .then_some(())
        },
    );

    // Started on B from A, by naming B's place.
    let known: Vec<_> = agents(&b)
        .iter()
        .map(|listed| listed["pid"].clone())
        .collect();
    let launched = a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": project, "placement": "terminal", "place": "b"}),
    );
    assert_eq!(launched["placement"], "terminal", "{launched}");
    assert_eq!(launched["project"], "b-project", "{launched}");
    let started = wait(
        || format!("it starts on B: {launched}; B lists {:?}", agents(&b)),
        || {
            agents(&b)
                .into_iter()
                .find(|listed| !known.contains(&listed["pid"]) && listed["session_id"] != "")
                .and_then(|listed| listed["pid"].as_u64())
        },
    ) as u32;
    let started = b.0.agent_at(started);
    let made = wait(
        || "A lists the agent it started on B".into(),
        || {
            agents_of(&a, &ids["b"])
                .into_iter()
                .find(|listed| listed["worker"]["pid"] == started.pid)
        },
    );
    assert!(
        made["process_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:worker:"),
        "{made}"
    );
    assert!(
        !agents(&a)
            .iter()
            .any(|listed| listed["worker"].is_null() && listed["pid"] == started.pid),
        "A lists B's agent as its own"
    );

    // B's own project, listed from A, with B its default place.
    let projects = a.call("list_projects", json!({}));
    let listed_project = projects["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["name"] == "b-project")
        .unwrap_or_else(|| panic!("{projects}"));
    assert!(
        listed_project["places"]
            .as_array()
            .unwrap()
            .iter()
            .any(|place| place["place"] == "b" && !place["checkout"].is_null()),
        "{listed_project}"
    );
    assert_eq!(listed_project["default_place"], "b", "{listed_project}");

    // B leaves and joins again: the same worker, its id and name, each of
    // its agents listed once in A.
    let keys_of = |of: &str| {
        let mut keys: Vec<String> = agents_of(&a, of)
            .iter()
            .map(|listed| listed["process_key"].as_str().unwrap().to_owned())
            .collect();
        keys.sort();
        keys
    };
    let before = wait(
        || "A lists B's agents".into(),
        // The one started from A; the first was deleted from A.
        || Some(keys_of(&ids["b"])).filter(|keys| keys.len() == 1),
    );
    leave(&b);
    wait(
        || "B unenrolled".into(),
        || (!listed(&coordinator).contains_key("b")).then_some(()),
    );
    b.0.enroll(&b_url, &coordinator.invite("b"), Some("another"), &[])
        .unwrap();
    wait(|| "B links again".into(), || linked(&b));
    assert_eq!(listed(&coordinator)["b"]["id"], ids["b"].as_str());
    assert_eq!(enrollment(&b)["worker_id"], ids["b"].as_str());
    wait(
        || format!("A lists {:?}, not {before:?}", keys_of(&ids["b"])),
        || (keys_of(&ids["b"]) == before).then_some(()),
    );

    // B gone: unreachable, and its agents leave A's view.
    b.0.stop_now().unwrap();
    b_relay.cut(true);
    wait(
        || format!("B unreachable: {:?}", listed(&coordinator)),
        || (listed(&coordinator)["b"]["state"] == "unreachable").then_some(()),
    );
    assert_eq!(listed(&coordinator)["a"]["state"], "linked");
    wait(
        || "B's agents leave A's view".into(),
        || agents_of(&a, &ids["b"]).is_empty().then_some(()),
    );

    // A removed: its token refused.
    coordinator.call("coordinator_remove", json!({"id": ids["a"]}));
    assert!(!listed(&coordinator).contains_key("a"));
    wait(
        || "A reads unreachable".into(),
        || (a.status()["state"] == "unreachable").then_some(()),
    );
    let refused = client::exchange_within(
        &coordinator.direct,
        Own::Hello(LinkHello {
            worker_id: ids["a"].clone(),
            token,
            protocol: LINK_PROTOCOL,
            version: env!("CARGO_PKG_VERSION").into(),
            revision: None,
            build: both["a"]["build"].as_str().unwrap().into(),
            app_url: None,
            master_harness: None,
            master_logins: None,
            plugins_state: None,
        }),
        WAIT,
    );
    match refused {
        Ok(Own::Refused { error }) => assert!(error.contains("revoked"), "{error}"),
        other => panic!("not refused: {other:?}"),
    }

    // N never dialed and reads off; it joins, links, and leaves alone again.
    assert_eq!(n.status(), json!({"state": "off", "leases": []}));
    n.0.enroll(&url, &coordinator.invite("desk"), None, &[])
        .unwrap();
    wait(|| "N links".into(), || linked(&n));
    assert_eq!(listed(&coordinator)["desk"]["state"], "linked");
    leave(&n);
    let config = std::fs::read_to_string(n.0.config()).unwrap();
    assert!(!config.contains("[coordinator]"), "{config}");
    assert!(config.contains("terminal-tmux"), "{config}");
    wait(
        || "N goes off".into(),
        || (n.status()["state"] == "off").then_some(()),
    );
    assert!(!listed(&coordinator).contains_key("desk"));
}

/// A reply naming an image on its worker, read by a reader away from that
/// disk (another worker, the coordinator's app) with `load_images`: the image
/// comes loaded, as bytes, and no path; read without, it names the file.
#[test]
fn a_reply_read_with_load_images_brings_its_images_loaded_on_its_worker() {
    let worker = Worker::start("solo", "");
    let project = worker.0.dir.join("solo-project");
    std::fs::create_dir_all(&project).unwrap();
    let agent = worker.0.start_agent(&project, "reply-images");
    // The fixture harness is served once per process, outside the worker's
    // instance: it finds this worker's transcripts through the process's own.
    // SAFETY: this test's process alone, set before any harness reads it.
    unsafe {
        std::env::set_var(
            "FIXTURE_AGENT_DIR",
            worker.0.agents_dir().join("fixture-home"),
        )
    };
    let key = wait(
        || "the worker lists its agent".into(),
        || {
            agents(&worker)
                .into_iter()
                .find(|listed| listed["pid"] == agent.pid)
                .map(|listed| listed["conversation_key"].clone())
        },
    );
    let png = {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 0, 0, 255]).unwrap();
        writer.finish().unwrap();
        bytes
    };
    let shot = project.join("shot.png");
    std::fs::write(&shot, &png).unwrap();
    let baseline = wait(
        || "a baseline in the agent's transcript".into(),
        || {
            let read = worker.owner("read_agent_messages", json!({"id": key}));
            (!read["cursor"].as_str()?.is_empty() && read["supported"] == true)
                .then(|| read["cursor"].clone())
        },
    );
    worker
        .0
        .reply(&agent, &format!("Here: ![shot]({})", shot.display()));
    let read = |load: bool| {
        wait(
            || "the reply is read".into(),
            || {
                let read = worker.owner(
                    "read_agent_messages",
                    json!({"id": key, "cursor": baseline, "load_images": load}),
                );
                read["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|message| {
                        message["text"]
                            .as_str()
                            .is_some_and(|text| text.contains("Here:"))
                    })
                    .cloned()
            },
        )
    };
    use base64::Engine as _;
    let loaded = read(true);
    assert_eq!(
        loaded["images"][0]["data"],
        base64::engine::general_purpose::STANDARD.encode(&png),
        "{loaded}"
    );
    assert!(
        loaded
            .get("image_refs")
            .is_none_or(|refs| refs == &json!([])),
        "{loaded}"
    );
    let named = read(false);
    assert_eq!(
        named["image_refs"],
        json!([shot.display().to_string()]),
        "{named}"
    );
}
