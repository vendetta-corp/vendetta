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
        || worker.0.run(crate::worker::harnesses::known),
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
        || refuses("(c: fixture is signed out)"),
    );

    // Whoever asks, and past a computer that is signed out.
    assert_eq!([turn(&a), turn(&b), turn(&b)], ["a", "b", "a"]);

    // B has not the project: it clones it, and the launch goes on there.
    let checkout = a.0.dir.join("shop");
    forge.clone(&url, &checkout);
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
        "harness_not_ready: no computer could start it (a: harness_not_ready: fixture is signed out; b: harness_not_ready: fixture is signed out)"
    );
    // A computer named is started on as before: its own screen says to sign in.
    assert_eq!(a.owner("create_agent", chat("b"))["checked"], true);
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
