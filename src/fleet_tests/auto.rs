//! Auto (`coordinator/auto.rs`): the computers take turns, whichever worker
//! asks; one without the project clones it first, one that is signed out or
//! has not the harness is passed over, and one whose answer is lost ends the
//! launch, so that no second agent starts.

use super::*;
use vendetta_protocol::rpc::projects::AUTO;

const ID: &str = "git:git.example.dev/team/shop";

/// How many agents of its own `worker` lists.
fn agents(worker: &Worker) -> usize {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["worker"].is_null())
        .count()
}

fn chat(place: &str) -> Value {
    json!({"provider": "fixture", "project_id": "chats", "place": place, "check_only": true})
}

/// The place a chat's check on Auto from `worker` gets.
fn turn(worker: &Worker) -> String {
    let checked = worker.owner("create_agent", chat(AUTO));
    assert_eq!(checked["checked"], true, "{checked}");
    assert!(checked["refused"].is_null(), "{checked}");
    checked["place"].as_str().unwrap().to_owned()
}

fn signed_out(worker: &Worker) -> PathBuf {
    worker.0.dir.join("agents/fixture-home/signed-out")
}

/// The coordinator's pick for `worker`, `refused` left out: a turn, when there is one.
fn pick(worker: &Worker, refused: &[&str]) -> Result<Value> {
    worker.0.run(|| {
        vendetta_base::link::ask(
            &vendetta_base::link::link().unwrap(),
            "fleet_pick_place",
            json!({"harness": "fixture", "refused": refused}),
            WAIT,
        )
    })
}

/// `worker` has judged its harnesses.
fn judged(worker: &Worker) {
    wait(
        || "its harnesses are judged".into(),
        || (worker.0).run(|| crate::worker::harnesses::known(worker.0.config())),
    );
}

#[test]
fn computers_take_turns_and_one_that_cannot_start_it_is_passed_over() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("HARNESSES", "300"),
    ]);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("README", "shop\n")]);
    let coordinator = Coordinator::start("");
    let [a, b, c] = thread::scope(|scope| {
        ["a", "b", "c"]
            .map(|name| {
                let forge = &forge;
                scope.spawn(move || {
                    Worker::with_tmux(name, Some(forge), |dir| {
                        format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
                    })
                })
            })
            .map(|started| started.join().unwrap())
    });
    std::fs::write(signed_out(&c), "").unwrap();
    for (worker, name) in [(&a, "a"), (&b, "b"), (&c, "c")] {
        worker.join(&coordinator, name);
    }
    let refuses = |only: &str| {
        let error = format!("{:#}", pick(&a, &["a", "b"]).err()?);
        error.contains(only).then_some(())
    };
    wait(
        || "C tells that it is signed out".into(),
        || refuses("On c: fixture is signed out."),
    );

    // Whoever asks, and past a computer that is signed out.
    assert_eq!([turn(&a), turn(&b), turn(&b)], ["a", "b", "a"]);

    // B has not the project: it clones it, and the launch goes on there.
    let checkout = a.0.dir.join("shop");
    forge.clone(&url, &checkout);
    let before = agents(&a);
    a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": checkout}),
    );
    wait(
        || "B gets the record".into(),
        || {
            std::fs::read_to_string(b.state().join("projects.json"))
                .is_ok_and(|text| text.contains(ID))
                .then_some(())
        },
    );
    wait(
        || "A lists its agent".into(),
        || (agents(&a) == before + 1).then_some(()),
    );
    let (on_a, on_b) = (agents(&a), agents(&b));
    let mut asked = Vec::new();
    let launched = vendetta_protocol::rpc::projects::create_after_job(
        |method, arguments| {
            if method == "create_agent" {
                asked.push(arguments["place"].clone());
            }
            a.try_owner(method, arguments)
        },
        json!({"provider": "fixture", "project_id": ID, "place": AUTO}),
        Duration::from_millis(100),
        |_| {},
    )
    .unwrap();
    assert_eq!(launched["place"], "b", "{launched}");
    assert_eq!(asked, [AUTO, "b"]);
    assert!(b.0.dir.join("projects/shop/.git").is_dir());
    wait(
        || "the agent runs on B".into(),
        || (agents(&b) == on_b + 1).then_some(()),
    );
    assert_eq!(agents(&a), on_a);

    // C signs in, and has its turn.
    std::fs::remove_file(signed_out(&c)).unwrap();
    let picked = wait(
        || "C tells that it is signed in".into(),
        || pick(&a, &["a", "b"]).ok(),
    );
    assert_eq!(picked["place"], "c", "{picked}");
    assert_eq!([turn(&a), turn(&a), turn(&a)], ["a", "b", "c"]);
}

/// What the forms read: Auto is offered with a second computer to pick from,
/// and a place the owner sets is the project's on every worker, until Auto again.
#[test]
fn auto_is_offered_with_several_computers_until_the_owner_sets_a_place() {
    timers(&[("COORDINATOR_POLL", "200"), ("PROJECT_READ", "500")]);
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, None, |_| String::new()));
    let chats = |worker: &Worker| {
        let listed = worker.owner("list_projects", json!({}));
        let mut projects = listed["projects"].as_array().unwrap().iter();
        projects.find(|project| project["id"] == "chats").cloned()
    };
    let shows = |worker: &Worker, auto: bool, pinned: bool| {
        wait(
            || format!("auto {auto}, pinned {pinned}: {:?}", chats(worker)),
            || {
                let chats = chats(worker)?;
                (chats["auto"] == true).eq(&auto).then_some(())?;
                (chats["pinned"] == true).eq(&pinned).then_some(chats)
            },
        )
    };
    a.join(&coordinator, "a");
    shows(&a, false, false);
    b.join(&coordinator, "b");
    shows(&a, true, false);
    // B's name comes with the records, after its lists.
    wait(
        || "A knows B as a place".into(),
        || {
            let set = json!({"id": "chats", "default_place": "b"});
            a.try_owner("project_set", set).ok()
        },
    );
    assert_eq!(shows(&a, true, true)["default_place"], "b");
    assert_eq!(shows(&b, true, true)["default_place"], "host");
    b.owner("project_set", json!({"id": "chats", "default_place": AUTO}));
    assert_eq!(shows(&a, true, false)["default_place"], "b");
    // By A's own name, as the coordinator's app relayed through A names it.
    a.owner("project_set", json!({"id": "chats", "default_place": "a"}));
    assert_eq!(shows(&a, true, true)["default_place"], "host");
    let gone = json!({"id": "chats", "default_place": "gone"});
    let refused = format!("{:#}", a.try_owner("project_set", gone).unwrap_err());
    assert!(refused.contains("place_unknown"), "{refused}");
}

/// From a folder that only A's checkout has, as the chooser starts it: each
/// computer in turn takes the project, B once it cloned it, and a manager of
/// A's agent too, tagged by the key it had before its conversation was known.
#[test]
fn a_start_from_a_folder_of_one_computer_alone_runs_on_each() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
    ]);
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("README", "shop\n")]);
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| {
        Worker::with_tmux(name, Some(&forge), |dir| {
            format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
        })
    });
    for (worker, name) in [(&a, "a"), (&b, "b")] {
        worker.join(&coordinator, name);
        judged(worker);
    }
    let folder = a.0.dir.join("shop/drafts");
    forge.clone(&url, &a.0.dir.join("shop"));
    std::fs::create_dir_all(&folder).unwrap();
    let starting = a.0.agents_dir().join("starting");
    std::fs::create_dir_all(a.0.agents_dir()).unwrap();
    std::fs::write(&starting, "").unwrap();
    a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": folder}),
    );
    // As the chooser lists the agent the owner tags, right after it started.
    let tagged = wait(
        || "A lists its agent".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            let key = listed["agents"][0]["conversation_key"].as_str()?;
            (!key.is_empty()).then(|| key.to_owned())
        },
    );
    std::fs::remove_file(&starting).unwrap();
    let conversation = wait(
        || "its conversation is known".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            let key = listed["agents"][0]["conversation_key"].as_str()?;
            (key != tagged).then(|| key.to_owned())
        },
    );
    wait(
        || "B gets the record".into(),
        || {
            std::fs::read_to_string(b.state().join("projects.json"))
                .is_ok_and(|text| text.contains(ID))
                .then_some(())
        },
    );
    let start = |more: Value| {
        let mut asked = json!({"provider": "fixture", "project_id": ID, "place": AUTO});
        let fields = asked.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        vendetta_protocol::rpc::projects::create_after_job(
            |method, arguments| a.try_owner(method, arguments),
            asked,
            Duration::from_millis(100),
            |_| {},
        )
        .unwrap()
    };
    let places = [(), ()].map(|()| start(json!({}))["place"].clone());
    assert_eq!(places, [json!("a"), json!("b")]);
    assert!(b.0.dir.join("projects/shop/.git").is_dir());
    let team = json!({"manager": true, "members": [tagged]});
    let managers = [(), ()].map(|()| start(team.clone()));
    let places = managers.each_ref().map(|started| &started["place"]);
    assert_eq!(places, [&json!("a"), &json!("b")]);
    // Both lead it, wherever they run.
    wait(
        || format!("both managers lead it: {}", a.call("teams", json!({}))),
        || {
            let teams = a.call("teams", json!({})).to_string();
            (teams.matches(&conversation).count() >= 2).then_some(())
        },
    );
}

/// The coordinator still takes B for signed in, and B says that it is not, before it
/// saves anything: the next is asked.
#[test]
fn a_computer_that_refuses_clearly_passes_the_launch_on() {
    timers(&[("COORDINATOR_POLL", "200"), ("HARNESSES", "600000")]);
    let forge = Forge::new();
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, Some(&forge), |_| String::new()));
    for (worker, name) in [(&a, "a"), (&b, "b")] {
        worker.join(&coordinator, name);
        judged(worker);
    }
    std::fs::write(signed_out(&a), "").unwrap();
    assert_eq!([turn(&b), turn(&a)], ["b", "b"]);

    // None is left: each says why.
    std::fs::write(signed_out(&b), "").unwrap();
    let error = format!("{:#}", a.try_owner("create_agent", chat(AUTO)).unwrap_err());
    assert_eq!(
        error,
        "harness_not_ready: No computer can start fixture now. On a: fixture is signed out. On b: fixture is signed out."
    );
    // A computer named is started on as before: its own screen says to sign in.
    assert_eq!(a.owner("create_agent", chat("b"))["checked"], true);
}

/// A form names the model most computers start with: one whose harness has no
/// login for it passes the launch on, and when named, starts on its own.
#[test]
fn a_computer_without_the_models_login_passes_a_forms_launch_on() {
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::LOGINS, "claude,codex") };
    timers(&[("COORDINATOR_POLL", "200"), ("HARNESSES", "600000")]);
    let coordinator = Coordinator::start("");
    let [a, b] = [("a", "openai-codex/gpt"), ("b", "anthropic/opus")].map(|(name, model)| {
        let worker = Worker::with_tmux(name, None, |_| {
            format!("[harnesses.fixture]\nmodels = [{model:?}]\n")
        });
        worker.join(&coordinator, name);
        judged(&worker);
        worker
    });
    let form = |place: &str, model: &str| {
        let mut launch = chat(place);
        launch["fit"] = json!(true);
        launch["model"] = json!(model);
        launch
    };
    for _ in 0..2 {
        let checked = a.owner("create_agent", form(AUTO, "anthropic/opus"));
        assert_eq!(checked["place"], "b", "{checked}");
    }
    let error = format!(
        "{:#}",
        b.try_owner("create_agent", form(AUTO, "zai/glm"))
            .unwrap_err()
    );
    assert!(
        error.contains("On a: fixture has no login for zai/glm."),
        "{error}"
    );
    let named = a.owner("create_agent", form("a", "anthropic/opus"));
    assert_eq!(named["checked"], true, "{named}");
}

/// B takes the launch and its link goes before it answers: it may have started
/// the agent, so no other is asked. A stand-in that tells no harnesses, as one
/// of last week's, is a candidate still.
#[test]
fn a_lost_answer_never_starts_a_second_agent() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("HARNESSES", "300"),
        ("FLEET_REASK", "500"),
    ]);
    let coordinator = Coordinator::start("");
    let a = Worker::with_tmux("a", None, |_| String::new());
    a.join(&coordinator, "a");
    assert_eq!(turn(&a), "a");
    let b = StandIn::join(&coordinator, "b");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let link: Arc<Mutex<Option<Linked>>> = Arc::default();
    let linked = b.link_speaking(
        &coordinator,
        vendetta_protocol::rpc::coordinator::WORKERS_PROTOCOL,
        {
            let (asked, link) = (asked.clone(), link.clone());
            Arc::new(move |method, params| {
                anyhow::ensure!(method == "create_agent", "b serves no {method}");
                asked.lock().unwrap().push(params);
                if let Some(link) = link.lock().unwrap().as_ref() {
                    link.close();
                }
                Ok(json!({}))
            })
        },
    );
    *link.lock().unwrap() = Some(linked);
    let before = agents(&a);
    let error = a
        .try_owner(
            "create_agent",
            json!({"provider": "fixture", "project_id": "chats", "place": AUTO}),
        )
        .unwrap_err();
    assert!(settled(&error), "{error:#}");
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    // It is too old to know the field.
    assert!(asked[0]["picked"].is_null(), "{asked:?}");
    assert_eq!(agents(&a), before);
    // B is away: A has the next turn too.
    assert_eq!(turn(&a), "a");
}

/// Whether `error` says that the call may have run.
fn settled(error: &anyhow::Error) -> bool {
    vendetta_base::link::settled::cut_off(error) || format!("{error:#}").contains("may have run")
}

/// Off the coordinator, Auto is this computer.
#[test]
fn without_a_coordinator_auto_is_this_computer() {
    let a = Worker::with_tmux("a", None, |_| String::new());
    let before = agents(&a);
    let started = a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": "chats", "place": AUTO}),
    );
    assert!(started["pane"].is_string(), "{started}");
    wait(
        || "it runs here".into(),
        || (agents(&a) == before + 1).then_some(()),
    );
}

/// A launch that names a role and no harness takes the role's, not this
/// computer's default, for the pick and for the agent, whoever asks.
#[test]
fn a_roles_harness_is_what_auto_picks_and_starts() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    // Its default is a harness it has no program for.
    let a = Worker::with_tmux("a", None, |dir| {
        let rules = dir.join("rules");
        std::fs::create_dir_all(&rules).unwrap();
        std::fs::write(
            rules.join("vendetta-workflow.toml"),
            "vendetta_workflow = 1\nname = \"rules\"\nversion = \"1.0.0\"\n\n\
             [roles.reviewer]\nbase = \"agent\"\nharness = \"fixture\"\n",
        )
        .unwrap();
        format!("[harnesses]\ndefault = \"routed\"\n[workflows.rules]\npath = {rules:?}\n")
    });
    a.join(&coordinator, "a");
    judged(&a);
    let launch = |role: Option<&str>| {
        let mut launch = json!({"project_id": "chats", "place": AUTO});
        if let Some(role) = role {
            launch["role"] = json!(role);
        }
        launch
    };
    let refused = |role| {
        format!(
            "{:#}",
            a.try_owner("create_agent", launch(role)).unwrap_err()
        )
    };
    assert!(
        refused(None).contains("No computer can start routed"),
        "{}",
        refused(None)
    );
    let unknown = refused(Some("nobody"));
    assert!(
        unknown.contains("role nobody") && unknown.contains("--provider"),
        "{unknown}"
    );

    let started = a.owner("create_agent", launch(Some("reviewer")));
    assert_eq!(
        (&started["provider"], &started["place"]),
        (&json!("fixture"), &json!("a"))
    );
    let folder = a.0.dir.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let creator = a.0.start_agent(&folder, "creator");
    let started =
        a.0.as_agent(&creator, "create_agent", launch(Some("reviewer")));
    let started = started.unwrap();
    assert_eq!(
        (&started["provider"], &started["place"]),
        (&json!("fixture"), &json!("a"))
    );
}

/// A project that no other computer can clone stays with those that have it.
#[test]
fn a_project_without_a_remote_stays_with_the_computers_that_have_it() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
    ]);
    let forge = Forge::new();
    let coordinator = Coordinator::start("");
    let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, Some(&forge), |_| String::new()));
    for (worker, name) in [(&a, "a"), (&b, "b")] {
        worker.join(&coordinator, name);
        judged(worker);
    }
    let folder = a.0.dir.join("notes");
    std::fs::create_dir_all(&folder).unwrap();
    let made = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&folder)
        .status();
    assert!(made.unwrap().success());
    a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": folder}),
    );
    let id = wait(
        || {
            format!(
                "the project is listed: {}",
                b.owner("list_projects", json!({}))
            )
        },
        || {
            let listed = b.owner("list_projects", json!({}));
            let mut projects = listed["projects"].as_array()?.iter();
            let notes = projects.find(|project| project["name"] == "notes")?;
            notes["checkouts"].as_array()?.first()?;
            Some(notes["id"].as_str()?.to_owned())
        },
    );
    assert!(!id.starts_with("git:"), "{id}");
    let mut launch = chat(AUTO);
    launch["project_id"] = json!(id);
    for worker in [&a, &b, &b] {
        assert_eq!(worker.owner("create_agent", launch.clone())["place"], "a");
    }
    // Chats goes on in turn.
    assert_eq!(turn(&a), "b");

    // One the coordinator has not heard of yet is no computer's that lacks it:
    // each is asked, and says so itself.
    launch["project_id"] = json!("local:elsewhere");
    let error = format!("{:#}", a.try_owner("create_agent", launch).unwrap_err());
    assert!(
        ["On a: ", "On b: "].iter().all(|on| error.contains(on))
            && !error.contains("it lacks the project"),
        "{error}"
    );
}

/// A sandbox that has the name from before is never taken for any computer.
#[test]
fn auto_is_refused_where_a_sandbox_has_the_name() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let a = Worker::with_tmux("a", None, |_| String::new());
    let entry = json!({"repo": a.0.dir.join("auto"), "origin": "existing", "created_ms": 1});
    a.0.run(|| {
        use vendetta_people::people::sandboxes::projects;
        projects::update(&vendetta_protocol_rt::state_directory(), |projects| {
            projects.insert("auto".into(), serde_json::from_value(entry)?);
            Ok(())
        })
    })
    .unwrap();
    a.join(&coordinator, "a");
    for place in [AUTO, "a/auto"] {
        let error = format!(
            "{:#}",
            a.try_owner("create_agent", chat(place)).unwrap_err()
        );
        assert!(
            error.contains("a sandbox is called auto") && error.contains("rename it"),
            "{place}: {error}"
        );
    }
}

/// The example program of docs/plugins.md, run by the coordinator, picks the
/// computer with the fewest agents, whosever turn it is.
#[test]
fn the_owners_program_picks_the_computer() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("LEASE_TTL", "1000"),
    ]);
    let docs = include_str!("../../docs/plugins.md");
    let (_, section) = docs.split_once("### Pick the computer yourself").unwrap();
    let (_, code) = section.split_once("```python\n").unwrap();
    let (code, _) = code.split_once("```").unwrap();
    let folder = vendetta_layers_testing::tempdir().unwrap();
    let program = folder.path().join("fewest-agents.py");
    std::fs::write(&program, code).unwrap();
    let coordinator = Coordinator::start("");
    let places =
        format!("[plugins.places]\ncommand = [\"python3\", {program:?}]\nruns = \"once\"\n");
    let [a, b] = ["a", "b"].map(|name| {
        let config = if name == "a" {
            places.clone()
        } else {
            String::new()
        };
        Worker::with_tmux(name, None, |_| config)
    });
    for (worker, name) in [(&a, "a"), (&b, "b")] {
        worker.join(&coordinator, name);
        judged(worker);
    }
    let before = agents(&b);
    for _ in 0..2 {
        a.owner("create_agent", json!({"provider": "fixture"}));
    }
    // In turn it would be the other each time.
    wait(
        || "each pick is B's".into(),
        || (0..3).all(|_| turn(&a) == "b").then_some(()),
    );
    assert_eq!(agents(&b), before);
}
