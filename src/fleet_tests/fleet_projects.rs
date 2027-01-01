//! Projects the coordinator holds (once `tests/coordinator_projects.py`):
//! workers A and B, each on a tmux server of its own with a checkout of one
//! forge repository. One record holds both checkouts and settles; a launch
//! from A on place `b` starts on B and takes its first message; the file's
//! agent with `on = { place = "b" }`, trusted on A, starts on B and stays
//! there across A's restart; the file's workflow reaches B's agents; with
//! the coordinator down, `project_set` and trust are refused and a new
//! checkout reaches B on relink; `master_worker = "b"` moves the file and
//! its binding to B; and B's local project and Chats start on B from A.

use super::*;

const ID: &str = "git:git.example.dev/team/shop";
const FILE: &str = "workflows = [\"shop-rules\"]\n\n[agents.remote]\nprovider = \"fixture\"\non = { place = \"b\" }\n";
/// Installed on both workers, scoped elsewhere: only the file turns it on.
const RULES: &str = "vendetta_workflow = 1\nname = \"shop-rules\"\nversion = \"1.0.0\"\n\n[instructions]\nall = \"all.md\"\n";

fn projects(worker: &Worker) -> Vec<Value> {
    worker.call("list_projects", json!({}))["projects"]
        .as_array()
        .unwrap()
        .clone()
}

fn project(worker: &Worker) -> Option<Value> {
    projects(worker)
        .into_iter()
        .find(|project| project["id"] == ID)
}

/// Its record's checkouts: (worker, place, path).
fn checkouts(worker: &Worker) -> std::collections::BTreeSet<(String, String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    project(worker)
        .and_then(|project| project["checkouts"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|checkout| {
            (
                text(&checkout["worker"]),
                text(&checkout["place"]),
                text(&checkout["path"]),
            )
        })
        .collect()
}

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

/// Its project files by folder.
fn files(worker: &Worker) -> std::collections::HashMap<String, Value> {
    worker.call("project_files", json!({}))["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| (file["folder"].as_str().unwrap().to_owned(), file.clone()))
        .collect()
}

/// The file's declared agent `remote` in `folder`, as `worker` runs it.
fn remote(worker: &Worker, folder: &str) -> Value {
    files(worker)
        .get(folder)
        .and_then(|file| file["agents"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .find(|agent| agent["id"] == "remote")
        .unwrap_or(Value::Null)
}

fn path(path: &std::path::Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn a_project_has_checkouts_on_each_worker_and_its_file_places_an_agent_on_b() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
    ]);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("vendetta.toml", FILE)]);
    let coordinator = Coordinator::start("");
    let (a, b) = thread::scope(|scope| {
        let start = |name: &'static str| {
            let forge = &forge;
            scope.spawn(move || {
                Worker::with_tmux(name, Some(forge), |dir| {
                    let rules = dir.join("shop-rules");
                    std::fs::create_dir_all(&rules).unwrap();
                    std::fs::write(rules.join("vendetta-workflow.toml"), RULES).unwrap();
                    std::fs::write(rules.join("all.md"), "SHOP RULES\n").unwrap();
                    format!(
                        "[workflows.shop-rules]\npath = {rules:?}\nprojects = [\"elsewhere\"]\n"
                    )
                })
            })
        };
        let (a, b) = (start("a"), start("b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (a_checkout, b_checkout) = (a.0.dir.join("shop"), b.0.dir.join("shop"));
    forge.clone(&url, &a_checkout);
    forge.clone(&url, &b_checkout);
    // A first: it runs the Master, and so the project file.
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");

    // An agent in each worker's checkout makes the record there.
    for (worker, checkout) in [(&a, &a_checkout), (&b, &b_checkout)] {
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
    }
    let both: std::collections::BTreeSet<_> = [
        (String::new(), "host".to_owned(), path(&a_checkout)),
        (b_id.clone(), "b".to_owned(), path(&b_checkout)),
    ]
    .into();
    wait(
        || format!("A holds both checkouts: {:?}", checkouts(&a)),
        || (checkouts(&a) == both).then_some(()),
    );
    let mirrored: std::collections::BTreeSet<_> = [
        (String::new(), "host".to_owned(), path(&b_checkout)),
        (a_id.clone(), "a".to_owned(), path(&a_checkout)),
    ]
    .into();
    wait(
        || format!("B holds both checkouts: {:?}", checkouts(&b)),
        || (checkouts(&b) == mirrored).then_some(()),
    );
    let places: Vec<Value> = project(&a).unwrap()["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| place["place"].clone())
        .collect();
    assert!(
        places.contains(&json!("host")) && places.contains(&json!("b")),
        "{places:?}"
    );

    // Settled, the workers' syncs change nothing: the coordinator's records
    // stay as they are and tell neither worker of a change.
    let records = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("projects.json");
    let mut seen: Option<(std::time::SystemTime, Instant)> = None;
    wait(
        || "the coordinator's project records settle".into(),
        || {
            let stamp = std::fs::metadata(&records).ok()?.modified().ok()?;
            match seen {
                Some((was, since)) if was == stamp => {
                    (since.elapsed() >= Duration::from_secs(2)).then_some(())
                }
                _ => {
                    seen = Some((stamp, Instant::now()));
                    None
                }
            }
        },
    );

    // A launch from A on place b starts on B, in its checkout.
    let before = agents(&b).len();
    let launched = a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": "b"}),
    );
    assert!(!launched["pane"].is_null(), "{launched}");
    wait(
        || "the launch on b starts on B".into(),
        || (agents(&b).len() == before + 1).then_some(()),
    );
    assert!(
        agents(&b)
            .iter()
            .all(|agent| agent["cwd"] == path(&b_checkout).as_str()),
        "{:?}",
        agents(&b)
    );
    assert_eq!(agents(&a).len(), 1, "{:?}", agents(&a));

    // Its first message, as the apps send it after a deferred launch.
    let key = launched["process_key"].as_str().unwrap().to_owned();
    assert!(
        key.starts_with("vendetta:worker:") && key.contains(&b_id),
        "{launched}"
    );
    let delivered = wait(
        || "B's agent takes its first message from A".into(),
        || {
            let delivered = a.call(
                "deliver_first",
                json!({"agent": key, "wait_ms": 2000, "prompt": "first from A"}),
            );
            (delivered["outcome"] != "waiting").then_some(delivered)
        },
    );
    assert_eq!(delivered["outcome"], "sent", "{delivered}");
    let new = agents(&b)
        .into_iter()
        .find(|agent| agent["pane"] == launched["pane"])
        .unwrap_or_else(|| panic!("{:?}", agents(&b)));
    let new = b.0.agent_at(new["pid"].as_u64().unwrap() as u32);
    wait(
        || "the first message reaches the agent on B".into(),
        || {
            new.received()
                .iter()
                .any(|text| text.contains("first from A"))
                .then_some(())
        },
    );

    // The file's agent, trusted on A: placed on b by A alone, and kept there.
    let folder = path(&a_checkout);
    let found = wait(
        || format!("A reads the project file: {:?}", files(&a)),
        || files(&a).remove(&folder),
    );
    assert_eq!(found["state"], "untrusted", "{found}");
    assert!(
        !files(&b).contains_key(&path(&b_checkout)),
        "B reads a project file A runs"
    );
    // B lists it as A's, in its overview too, and the owner trusts it from there.
    let from_b = wait(
        || format!("B lists A's project file: {:?}", files(&b)),
        || files(&b).remove(&folder),
    );
    assert_eq!(from_b["worker"], "a", "{from_b}");
    assert_eq!(from_b["hash"], found["hash"]);
    let shown = b.call("overview", json!({}))["project_files"].clone();
    assert!(
        shown.as_array().unwrap().iter().any(|file| {
            file["folder"] == folder.as_str()
                && file["worker"] == "a"
                && file["state"] == "untrusted"
        }),
        "{shown}"
    );
    b.owner(
        "trust_project",
        json!({"folder": folder, "at": "a", "trusted": true, "hash": found["hash"]}),
    );
    wait(
        || format!("the declared agent runs: {}", remote(&a, &folder)),
        || (remote(&a, &folder)["state"] == "running").then_some(()),
    );
    assert_eq!(remote(&a, &folder)["place"], "b");
    let on_b = agents(&b).len();
    assert_eq!(on_b, before + 2, "{:?}", agents(&b));
    // B lists it as its own agent, by its own key, and asks A to start it by
    // the folder alone.
    let listed = wait(
        || format!("B lists its agent: {}", remote(&b, &folder)),
        || Some(remote(&b, &folder)).filter(|agent| agent["state"] == "running"),
    );
    assert_eq!(listed["place"], "host", "{listed}");
    assert!(
        agents(&b)
            .iter()
            .any(|agent| agent["conversation_key"] == listed["conversation_key"]),
        "{listed}"
    );
    let started = b.owner("start_declared", json!({"folder": folder, "id": "remote"}));
    assert_eq!(started["started"], true, "{started}");
    let refused = b
        .try_owner("start_declared", json!({"folder": folder, "id": "nobody"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("declares no agent nobody"),
        "{refused:#}"
    );

    // The file's workflow, applied by A, reaches B's own agent in its checkout.
    let mine = agents(&b)
        .into_iter()
        .find(|agent| agent["declared"].is_null() && agent["pane"] != launched["pane"])
        .unwrap()["conversation_key"]
        .clone();
    wait(
        || "the file's workflow reaches B".into(),
        || {
            b.owner("agent_instructions", json!({"key": mine}))["text"]
                .as_str()
                .is_some_and(|text| text.contains("SHOP RULES"))
                .then_some(())
        },
    );

    // A restarted: the placement sticks, and nothing more starts.
    let a = a.restart();
    wait(
        || "A links again".into(),
        || (a.status()["state"] == "linked").then_some(()),
    );
    wait(
        || {
            format!(
                "the declared agent runs after A's restart: {}",
                remote(&a, &folder)
            )
        },
        || (remote(&a, &folder)["state"] == "running").then_some(()),
    );
    assert_eq!(remote(&a, &folder)["place"], "b");
    assert_eq!(agents(&b).len(), on_b, "{:?}", agents(&b));
    assert_eq!(agents(&a).len(), 1, "{:?}", agents(&a));

    // Started on B by A's agent: its first message there is that agent's.
    let mine = agents(&a)[0]["pid"].as_u64().unwrap() as u32;
    let line = format!("{}created]", vendetta_protocol::prompt_lines::COMMAND_MODE);
    let created =
        a.0.as_agent(
            &a.0.agent_at(mine),
            "create_agent",
            json!({"provider": "fixture", "project_id": ID, "place": "b", "prompt": line}),
        )
        .unwrap();
    let new = wait(
        || format!("A's agent's launch starts on B: {created}"),
        || {
            agents(&b)
                .into_iter()
                .find(|agent| agent["pane"] == created["pane"])
        },
    );
    let new = b.0.agent_at(new["pid"].as_u64().unwrap() as u32);
    wait(
        || format!("its first message there: {:?}", new.received()),
        || {
            // After the workflows that go with a first message.
            let received = new.received();
            let last = received.first()?.lines().last()?;
            (last == format!("> {line}")).then_some(())
        },
    );
    let on_b = agents(&b).len();

    // The coordinator down: what it holds is refused; a new checkout is kept and merged on relink.
    coordinator.cut();
    wait(
        || "A sees the coordinator go".into(),
        || (a.status()["state"] == "unreachable").then_some(()),
    );
    for (method, params) in [
        ("project_set", json!({"id": ID, "name": "store"})),
        ("trust_project", json!({"project_id": ID, "trusted": false})),
    ] {
        let refused = a.try_owner(method, params).unwrap_err();
        assert!(
            format!("{refused:#}").contains("coordinator_unreachable"),
            "{refused:#}"
        );
    }
    // A cannot see B's agents now; it shows the agent waiting, and starts nothing for it.
    let state = remote(&a, &folder)["state"].clone();
    assert!(state == "running" || state == "waiting", "{state}");
    assert_eq!(agents(&b).len(), on_b);
    let side = a.0.dir.join("shop-side");
    forge.git(
        &a_checkout,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            side.to_str().unwrap(),
        ],
    );
    a.owner("create_agent", json!({"provider": "fixture", "cwd": side}));
    wait(
        || "A files its new checkout".into(),
        || {
            checkouts(&a)
                .contains(&(String::new(), "host".into(), path(&side)))
                .then_some(())
        },
    );
    coordinator.restore();
    wait(
        || format!("B gets A's new checkout: {:?}", checkouts(&b)),
        || {
            checkouts(&b)
                .contains(&(a_id.clone(), "a".into(), path(&side)))
                .then_some(())
        },
    );
    let renamed = a.owner("project_set", json!({"id": ID, "name": "store"}));
    assert_eq!(renamed["name"], "store", "{renamed}");
    wait(
        || "B gets the rename".into(),
        || project(&b).filter(|project| project["name"] == "store"),
    );

    // The Master moved to B: B runs the file now, taking up the binding.
    let b_folder = path(&b_checkout);
    let declared_on_b = || -> Vec<Value> {
        agents(&b)
            .into_iter()
            .filter(|agent| agent["declared"]["id"] == "remote")
            .collect()
    };
    let bound = remote(&a, &folder)["conversation_key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(bound.starts_with("vendetta:worker:"), "{bound}");
    // Not B's own Master, which starts as the Master moves there.
    let in_checkout = || -> Vec<Value> {
        agents(&b)
            .into_iter()
            .filter(|agent| agent["cwd"] == b_folder.as_str())
            .collect()
    };
    let on_b = in_checkout().len();
    assert!(on_b > 0, "{:?}", agents(&b));
    let config = coordinator
        .world
        .run(vendetta_base::settings::coordinator_file::config_path);
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        text.replacen(
            "[coordinator]\n",
            "[coordinator]\nmaster_worker = \"b\"\n",
            1,
        ),
    )
    .unwrap();
    wait(
        || format!("B takes the declared agent up: {}", remote(&b, &b_folder)),
        || (remote(&b, &b_folder)["state"] == "running").then_some(()),
    );
    assert_eq!(remote(&b, &b_folder)["place"], "host");
    wait(
        || "A no longer runs the project file".into(),
        || (!files(&a).contains_key(&folder)).then_some(()),
    );
    wait(
        || format!("B marks its declared agent: {:?}", agents(&b)),
        || (declared_on_b().len() == 1).then_some(()),
    );
    let inner = declared_on_b()[0]["conversation_key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        bound.ends_with(&format!("/{}:{inner}", inner.len())),
        "{bound} {inner}"
    );
    // Through a few of B's file passes (`PROJECT_READ`), still one, on its place.
    let settled = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < settled {
        assert_eq!(remote(&b, &b_folder)["state"], "running");
        assert_eq!(remote(&b, &b_folder)["place"], "host");
        let listed = in_checkout();
        assert_eq!(listed.len(), on_b, "{listed:?}");
    }

    // As the apps start one, checked first: B's local project by its default
    // place and on b, and Chats on b, all on B.
    let solo = b.0.dir.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    forge.git(&solo, &["init", "-q"]);
    forge.git(&solo, &["commit", "-q", "--allow-empty", "-m", "solo"]);
    b.owner("create_agent", json!({"provider": "fixture", "cwd": solo}));
    let solo_record = wait(
        || "A lists B's local project".into(),
        || {
            projects(&a)
                .into_iter()
                .find(|project| project["name"] == "solo")
        },
    );
    let solo_id = solo_record["id"].as_str().unwrap().to_owned();
    assert!(solo_id.starts_with("local:"), "{solo_id}");
    assert_eq!(solo_record["default_place"], "b", "{solo_record}");
    // B's own launch listed before counting: the project is known before its agent.
    wait(
        || format!("B lists its agent in solo: {:?}", agents(&b)),
        || {
            agents(&b)
                .iter()
                .any(|agent| agent["cwd"] == path(&solo).as_str())
                .then_some(())
        },
    );
    let before = agents(&b).len();
    for launch in [
        json!({"provider": "fixture", "project_id": solo_id}),
        json!({"provider": "fixture", "project_id": solo_id, "place": "b"}),
        json!({"provider": "fixture", "project_id": "chats", "place": "b"}),
    ] {
        let mut check = launch.clone();
        check["check_only"] = json!(true);
        let checked = a.owner("create_agent", check);
        assert_eq!(checked["checked"], true, "{launch} {checked}");
        assert!(
            checked["refused"].is_null() || checked["refused"] == false,
            "{checked}"
        );
        a.owner("create_agent", launch);
    }
    wait(
        || format!("the launches on b start: {:?}", agents(&b)),
        || (agents(&b).len() == before + 3).then_some(()),
    );
    let in_solo = agents(&b)
        .iter()
        .filter(|agent| agent["cwd"] == path(&solo).as_str())
        .count();
    assert_eq!(in_solo, 3, "{:?}", agents(&b));
    assert!(
        agents(&b)
            .iter()
            .any(|agent| agent["project_id"] == "chats")
    );
    assert!(
        agents(&a)
            .iter()
            .all(|agent| agent["cwd"] != path(&solo).as_str())
    );
}

/// A worker too old for a chat's id refuses the create's check, and the caller reads which one
/// is to be updated.
#[test]
fn an_older_worker_is_named_as_it_refuses_a_chats_id() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "icons = \"text\"\n");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let _link = b.link(
        &coordinator,
        Arc::new(|method, params| {
            anyhow::ensure!(method == "create_agent", "b serves no {method}");
            anyhow::ensure!(
                params["chat"].is_null(),
                "unknown field `chat`, expected one of `provider`, `cwd`"
            );
            Ok(json!({"checked": true}))
        }),
    );
    let mut check = json!({"provider": "fixture", "project_id": "chats", "place": "b",
        "check_only": true});
    wait(
        || {
            format!(
                "b takes a create: {:?}",
                a.try_owner("create_agent", check.clone())
            )
        },
        || {
            let checked = a.try_owner("create_agent", check.clone()).ok()?;
            (checked["checked"] == true && checked["place"].is_null()).then_some(())
        },
    );
    check["chat"] = json!("0b4f6a1e-3c1d-4d53-9a58-0d5f2c7e9b11");
    let refused = a.try_owner("create_agent", check).unwrap_err();
    assert_eq!(
        format!("{refused:#}"),
        "The computer b runs an older Vendetta. Update it, then try again."
    );
}
