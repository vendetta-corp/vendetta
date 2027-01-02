//! What an agent asks the owner for, a secret or an answer, shown on another
//! worker and decided there: the worker that runs the agent hears the decision,
//! a typed answer reaches it sealed, and one out of reach is said to be so.

use super::*;
use vendetta_protocol::{
    Event, Topic,
    secrets::{Changed, DecideArgs, RequestsAnswer},
};
use vendetta_secrets::Who;

const CODE: &str = "fixture-code-4821";

/// The cards `worker`'s owner sees, and the workers that did not answer.
fn cards(worker: &Worker) -> (Vec<Value>, Vec<String>) {
    let listed = worker.owner("secret_requests", json!({}));
    let listed: RequestsAnswer = serde_json::from_value(listed).unwrap();
    let cards = listed.requests.iter().map(|card| json!(card));
    let silent = listed.unanswered.into_iter().map(|silent| silent.name);
    (cards.collect(), silent.collect())
}

/// The id a worker gives its request `number`.
fn id(number: u64) -> String {
    format!("r-{number:016x}")
}

/// The key of the agent `worker` runs as `pid`, once it lists it.
fn listed_agent(worker: &Worker, pid: u32) -> String {
    wait(
        || format!("the worker lists agent {pid}"),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let agent = agents.find(|listed| listed["pid"] == pid)?;
            agent["conversation_key"].as_str().map(str::to_owned)
        },
    )
}

/// An open request of a stand-in's agent.
fn request(id: &str, access: &str) -> Value {
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let mut request = json!({"id": id, "access": access, "at_ms": 1,
        "expires_ms": 4_000_000_000_000_u64, "scopes": ["once"],
        "requester": {"kind": "agent", "conversation_key": conversation, "title": "Release"}});
    if access == "ask" {
        request["ask"] = json!({"label": "Code"});
    }
    request
}

/// A stand-in's answers: `open` its requests, and each decision given to `decide`.
fn asking(open: Value, decide: impl Fn(Value) -> Result<Value> + Send + Sync + 'static) -> Answer {
    Arc::new(move |method, params| match method {
        "secret_requests" => Ok(json!({"requests": open})),
        "secret_decide" => decide(params),
        "list_agents" => Ok(json!({"agents": []})),
        "list_history" => Ok(json!({"entries": []})),
        "list_projects" => Ok(json!({"projects": []})),
        "agent_notes" => Ok(json!({"notes": []})),
        _ => Ok(json!({})),
    })
}

/// The ids `worker` shows, once there are `count`.
fn shown(worker: &Worker, count: usize) -> Vec<String> {
    wait(
        || format!("{count} cards: {:?}", cards(worker)),
        || {
            let (cards, _) = cards(worker);
            let ids = cards.iter().map(|card| card["id"].as_str().unwrap());
            (cards.len() == count).then(|| ids.map(str::to_owned).collect())
        },
    )
}

#[test]
fn an_agents_ask_is_answered_from_another_worker() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    let key = listed_agent(&b, agent.pid);
    let ask = |args: Value| b.0.as_agent(&agent, "secret_ask", args);
    let router = a.0.subscribed(&[Topic::Secrets]);
    let pending = ask(json!({"label": "GitHub 2FA code", "wait_ms": 0})).unwrap_err();
    let request = format!("{pending:#}")
        .split("request ")
        .nth(1)
        .unwrap_or_else(|| panic!("{pending:#}"))
        .to_owned();

    // A hears of it, and shows it as B's agent's.
    wait(
        || "A hears of B's request".into(),
        || {
            let event = router.next_event(Duration::from_millis(200)).unwrap();
            (event
                == Some(Event::Secrets {
                    changed: vec![Changed::Requests],
                }))
            .then_some(())
        },
    );
    let (listed, unanswered) = cards(&a);
    assert_eq!((listed.len(), unanswered), (1, vec![]), "{listed:?}");
    let card = &listed[0];
    let id = vendetta_protocol::worker_prompt(&b_id, &request);
    assert_eq!(card["id"], id.as_str(), "{card}");
    assert_eq!(card["requester"]["worker"], "b", "{card}");
    assert_eq!(
        card["requester"]["conversation_key"],
        vendetta_protocol::worker_key(&b_id, &key).unwrap(),
        "{card}"
    );
    // B's own list names no worker: it is there.
    let (own, _) = cards(&b);
    assert_eq!(own[0]["id"], request.as_str());
    assert!(own[0]["requester"]["worker"].is_null(), "{own:?}");

    // The owner's alone to see and answer.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let answer = json!({"request": id, "allow": true, "value": CODE, "also": []});
    for (method, args) in [
        ("secret_requests", json!({})),
        ("secret_decide", answer.clone()),
    ] {
        let refused = a.0.as_agent(&caller, method, args).unwrap_err();
        assert!(
            format!("{refused:#}").contains("owner_only"),
            "{method}: {refused:#}"
        );
    }

    // Answered on A, B's agent takes the value, once.
    a.owner("secret_decide", answer.clone());
    let taken = ask(json!({"label": "GitHub 2FA code", "wait_ms": 0, "request": request}));
    assert_eq!(taken.unwrap(), json!({"value": CODE}));
    let again = a.try_owner("secret_decide", answer).unwrap_err();
    assert!(
        format!("{again:#}").contains("secrets_expired"),
        "{again:#}"
    );
    wait(
        || format!("the card is gone: {:?}", cards(&a)),
        || cards(&a).0.is_empty().then_some(()),
    );
}

/// The launch arguments `worker` gives the fixture harness now.
fn taken(worker: &Worker) -> Vec<String> {
    worker.0.run(|| {
        use vendetta_agents::agents::harnesses::Launch;
        let config = vendetta_base::config::Config::load(Some(worker.0.config().to_owned()));
        config
            .unwrap()
            .harnesses
            .policy("fixture")
            .unwrap()
            .arguments
    })
}

/// `vendetta secret decide ID --allow` answers an agent's ask with what is typed there,
/// this worker's own agent's and another's.
#[test]
fn an_agents_ask_is_answered_from_the_terminal() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    for asked in [&a, &b] {
        let agent = asked.0.start_agent(&asked.0.dir, "asks");
        listed_agent(asked, agent.pid);
        let ask = |args: Value| asked.0.as_agent(&agent, "secret_ask", args);
        ask(json!({"label": "Code", "wait_ms": 0})).unwrap_err();
        let id = shown(&a, 1).remove(0);
        let args = json!({"request": id, "allow": true});
        let said = vendetta_secrets::cli::decide(
            &|method, params| a.try_owner(method, params),
            serde_json::from_value(args).unwrap(),
            |label| {
                assert_eq!(label, "Code");
                Ok(CODE.as_bytes().to_vec().into())
            },
        )
        .unwrap();
        assert_eq!(said.outcome, "Sent.");
        let own = id.rsplit('/').next().unwrap();
        let taken = ask(json!({"label": "Code", "wait_ms": 0, "request": own}));
        assert_eq!(taken.unwrap(), json!({"value": CODE}));
        shown(&a, 0);
    }
}

/// The names of the workers a card stands for.
fn raised_by(card: &Value) -> Vec<String> {
    let requester = &card["requester"];
    assert_eq!(requester["kind"], "worker", "{card}");
    let also = requester["also"].as_array().into_iter().flatten();
    let mut names: Vec<String> = std::iter::once(requester)
        .chain(also)
        .map(|one| one["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// The owner's yes to all that `card` stands for, as a surface sends it.
fn allow(card: &Value) -> Value {
    let also = card["requester"]["also"].as_array().into_iter().flatten();
    let also: Vec<&Value> = also.map(|one| &one["request"]).collect();
    json!({"request": card["id"], "allow": true, "scope": "once", "also": also})
}

/// The coordinator's changed launch settings, which wait on B, are confirmed on
/// A from the card B raises with no agent asking: whole there, and B takes them.
#[test]
fn shared_launch_settings_are_confirmed_from_another_worker() {
    let long = "x".repeat(400);
    let coordinator = Coordinator::start(&format!(
        "[[shared]]\non = {{ worker = 'b' }}\n\
         settings.harnesses.fixture = {{ args = ['--one'], env = {{ LONG = '{long}' }} }}\n"
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let id = shown(&a, 1).remove(0);
    assert_eq!(vendetta_protocol::prompt_worker(&id).unwrap().0, b_id);
    let card = cards(&a).0.remove(0);
    assert_eq!(raised_by(&card), ["b"]);
    let details: Vec<&str> = card["confirm"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["detail"].as_str().unwrap())
        .collect();
    assert!(details.contains(&"\"[\\\"--one\\\"]\""), "{details:?}");
    let whole: String = details.iter().map(|line| line.trim_matches('"')).collect();
    assert!(whole.contains(&long), "{whole}");
    assert!(taken(&b).is_empty());
    a.owner(
        "secret_decide",
        json!({"request": id, "allow": true, "scope": "once"}),
    );
    assert_eq!(taken(&b), ["--one"]);
    assert!(b.call("owner_agents", json!({}))["shared"].is_null());
    shown(&a, 0);
}

/// B's changed `[secrets]`, which wait there, are confirmed on A from the card B
/// raises itself: a yes counts for the policy that card shows and no later one.
#[test]
fn a_workers_changed_secrets_are_confirmed_from_another_worker() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = Worker::start(
        "b",
        "[secrets]\nagent_vaults = ['pass://Builds']\napprovals = { telegram = false }\n",
    );
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    // The card of the one change, on A as on B itself.
    let card_of = |title: &str, detail: &str| {
        wait(
            || format!("A shows {title}: {:?}", cards(&a)),
            || {
                let there = cards(&a).0.pop()?;
                let own = cards(&b).0.pop()?;
                let rows = json!([{"title": title, "detail": detail}]);
                (there["confirm"] == own["confirm"] && there["confirm"]["changes"] == rows)
                    .then_some(there)
            },
        )
    };
    let card = |vault: &str| card_of(vault, "Agents see this vault");
    let policy = || b.owner("secret_policy", json!({}));
    let first = card("pass://Builds");
    let id = first["id"].as_str().unwrap();
    assert_eq!(vendetta_protocol::prompt_worker(id).unwrap().0, b_id);
    assert_eq!(raised_by(&first), ["b"]);
    let config = std::fs::read_to_string(b.0.config()).unwrap();
    std::fs::write(b.0.config(), config.replace("Builds", "Releases")).unwrap();
    a.try_owner("secret_decide", allow(&first)).unwrap_err();
    assert_eq!(
        policy()["config_pending"]["policy"]["agent_vaults"],
        json!(["pass://Releases"])
    );
    a.owner("secret_decide", allow(&card("pass://Releases")));
    let confirmed = policy();
    assert!(confirmed["config_pending"].is_null(), "{confirmed}");
    assert_eq!(
        confirmed["effective"]["agent_vaults"],
        json!(["pass://Releases"])
    );
    shown(&a, 0);
    // A platform's cards turned back on, alone.
    let config = std::fs::read_to_string(b.0.config()).unwrap();
    let on = config.replace("telegram = false", "telegram = true");
    assert_ne!(on, config);
    std::fs::write(b.0.config(), on).unwrap();
    let back = card_of(
        "telegram",
        "Shows agents' secret requests and takes your answers",
    );
    a.owner("secret_decide", allow(&back));
    assert!(policy()["config_pending"].is_null());
    shown(&a, 0);
}

/// The coordinator's own app shows no cards after its table turned them off,
/// until the owner confirmed on a worker that it does again.
#[test]
fn the_coordinators_app_shows_cards_again_once_the_owner_confirms() {
    use super::{
        app_delete::connect,
        served::{bridge, of_coordinator},
    };
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let a = Worker::start("a", "");
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let toml = of_coordinator(&toml);
    let off = Coordinator::start(&format!("{toml}secret_approvals = false\n"));
    a.join(&off, "a");
    let shows = |app: &vendetta_protocol_rt::Client| app.call("secret_requests", json!({}));
    let refused = format!("{:#}", shows(&connect(&socket)).unwrap_err());
    assert!(refused.contains("owner_only"), "{refused}");
    // Off asks nothing.
    let pending = |of: &Worker| of.owner("secret_policy", json!({}))["config_pending"].clone();
    assert!(pending(&a).is_null());

    // Started again on the same state, its table without the line.
    let state = (off.world).run(vendetta_coordinator::coordinator::state_directory);
    let (toml, socket) = {
        let folder = scratch.path().join("again");
        std::fs::create_dir(&folder).unwrap();
        bridge(&folder, "app", None)
    };
    let world = crate::world::coordinator::Coordinator::start_on(
        "again",
        &of_coordinator(&toml),
        &[],
        |to| {
            std::fs::create_dir_all(to).unwrap();
            let file = "secret-approvals-off.json";
            std::fs::copy(state.join(file), to.join(file)).unwrap();
        },
    );
    let on = Coordinator::of(world);
    let b = Worker::start("b", "");
    b.join(&on, "b");
    let waits = wait(
        || "B asks the owner".into(),
        || Some(pending(&b)).filter(|pending| !pending.is_null()),
    );
    let card = cards(&b).0.remove(0);
    assert_eq!(card["confirm"]["changes"][0]["title"], "coordinator-app");
    let app = connect(&socket);
    let refused = format!("{:#}", shows(&app).unwrap_err());
    assert!(refused.contains("owner_only"), "{refused}");
    let confirm = json!({"hash": waits["hash"]});
    app.call("secret_policy_confirm", confirm.clone())
        .unwrap_err();
    b.owner("secret_policy_confirm", confirm);
    shows(&app).unwrap();
    assert!(pending(&b).is_null());
}

/// The coordinator's app reads its `local://` key from the coordinator's own
/// store, with no `local-secrets` running, once the owner confirmed it; and
/// still with no worker linked.
#[test]
fn the_coordinators_app_reads_its_local_key_with_no_plugin_and_no_worker() {
    use super::{
        app_delete::connect,
        served::{bridge, of_coordinator},
    };
    use vendetta_local_secrets::{key::Creds, provider::Provider};
    use vendetta_protocol::{Caller, CallerKind};
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let a = Worker::start("a", "");
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let key = "local://MCP/push/token";
    let toml = format!(
        "{}token = {{ secret = \"{key}\" }}\n[plugins.local-secrets]\nenabled = false\n",
        of_coordinator(&toml)
    );
    let world = crate::world::coordinator::Coordinator::start_on("keys", &toml, &[], |state| {
        let store = state.join("plugins/vendetta/local-secrets");
        let owner = Caller {
            kind: CallerKind::Worker,
            plugin: None,
            on_behalf: None,
        };
        let item = json!({"vault": "MCP", "title": "push", "fields": {"token": "k-1"},
                "reason": "test"});
        Provider::new(store, Creds(None))
            .handle("save", item, &owner, &Default::default())
            .unwrap();
    });
    let coordinator = Coordinator::of(world);
    a.join(&coordinator, "a");
    let app = connect(&socket);
    let read = || app.call("secret_config", json!({"reference": key}));
    let waits = wait(
        || "A asks the owner".into(),
        || {
            let pending = a.owner("secret_policy", json!({}))["config_pending"].clone();
            (!pending.is_null()).then_some(pending)
        },
    );
    read().unwrap_err();
    a.owner("secret_policy_confirm", json!({"hash": waits["hash"]}));
    assert_eq!(read().unwrap()["value"], "k-1");
    coordinator.cut();
    wait(
        || "the coordinator has no worker".into(),
        || {
            let workers = coordinator.world.workers().unwrap();
            let state = vendetta_protocol::rpc::coordinator::WorkerState::Unreachable;
            (workers.iter().all(|worker| worker.state == state)).then_some(())
        },
    );
    assert_eq!(read().unwrap()["value"], "k-1");
}

/// Workers that wait for the very same are one card, and one yes goes to each,
/// which confirms what it holds itself; one that holds other values has its own.
#[test]
fn one_yes_confirms_the_same_change_on_every_worker() {
    let coordinator = Coordinator::start(
        "[[shared]]\nsettings.harnesses.fixture.args = ['--one']\n\
         [[shared]]\non = { worker = 'd' }\nsettings.harnesses.fixture.env.MODE = 'd'\n",
    );
    let workers = ["a", "b", "d"].map(|name| {
        let worker = Worker::start(name, "");
        worker.join(&coordinator, name);
        worker
    });
    let [a, b, d] = &workers;
    // Another that shows the very same, and fails to take the yes.
    let c = StandIn::join(&coordinator, "c");
    let own = wait(
        || "A raises its own".into(),
        || {
            let (cards, _) = cards(a);
            cards
                .into_iter()
                .find(|card| card["id"].as_str().unwrap().starts_with("r-"))
        },
    );
    let mut same = own.clone();
    same["requester"] = json!({"kind": "worker"});
    let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
    let hears = heard.clone();
    let link = c.link(
        &coordinator,
        asking(json!([same.clone()]), move |decision| {
            hears.lock().unwrap().push(decision);
            bail!("secrets_expired: no open request with that id")
        }),
    );
    let both = wait(
        || format!("two cards, one of three workers: {:?}", cards(a)),
        || {
            let (mut cards, _) = cards(a);
            cards.sort_by_key(raised_by);
            let names: Vec<_> = cards.iter().map(raised_by).collect();
            (names == [vec!["a", "b", "c"], vec!["d"]]).then_some(cards)
        },
    );
    let answer = a.owner("secret_decide", allow(&both[0]));
    let missed = answer["missed"].as_array().unwrap();
    assert_eq!(missed.len(), 1, "{answer}");
    let theirs = missed[0]["request"].as_str().unwrap();
    assert_eq!(vendetta_protocol::prompt_worker(theirs).unwrap().0, c.id);
    assert!(
        missed[0]["why"]
            .as_str()
            .unwrap()
            .contains("secrets_expired")
    );
    // Each is asked for its own alone.
    assert!(heard.lock().unwrap()[0].get("also").is_none());
    assert_eq!(
        (taken(a), taken(b)),
        (vec!["--one".into()], vec!["--one".into()])
    );
    assert!(taken(d).is_empty());
    // A yes to what was decided or changed since counts for nothing.
    let again = a.try_owner("secret_decide", allow(&both[0])).unwrap_err();
    assert!(
        format!("{again:#}").contains("secrets_expired"),
        "{again:#}"
    );
    a.owner("secret_decide", allow(&both[1]));
    assert_eq!(taken(d), ["--one"]);
    // One that went, and is back with another value, asks anew, by a card that names it alone.
    drop(link);
    let mut other = same;
    let confirm = &mut other["confirm"];
    for change in confirm["changes"].as_array_mut().unwrap() {
        change["detail"] = json!(change["detail"].as_str().unwrap().replace("--one", "--two"));
    }
    let rows: Vec<vendetta_protocol::secrets::ConfigChange> =
        serde_json::from_value(confirm["changes"].clone()).unwrap();
    let hash = vendetta_protocol::secrets::changes_hash(&rows);
    confirm["hash"] = json!(hash);
    other["id"] = json!(vendetta_protocol::secrets::raised_request_id(&hash));
    let link = c.link(&coordinator, asking(json!([other]), |_| Ok(json!({}))));
    wait(
        || format!("c asks anew: {:?}", cards(a)),
        || {
            let (cards, _) = cards(a);
            let names: Vec<_> = cards.iter().map(raised_by).collect();
            (names == [vec!["c"]] && cards[0].to_string().contains("--two")).then_some(())
        },
    );
    // Its link ends: A's chats hear of it, and find it not linked.
    let router = a.0.subscribed(&[Topic::Workers]);
    drop(link);
    wait(
        || format!("A hears that c left: {:?}", cards(a)),
        || {
            let event = router.next_event(Duration::from_millis(200)).unwrap();
            (event == Some(Event::Workers)).then_some(())
        },
    );
    let (listed, unanswered) = cards(a);
    assert!(listed.is_empty(), "{listed:?}");
    assert_eq!(unanswered.len(), 1);
    let answer = a.owner("secret_requests", json!({}));
    assert_ne!(answer["unanswered"][0]["asked"], true, "{answer}");
}

/// Shown and decided on another worker, a card keeps the rules of the one whose
/// agent asks: a repeat waits on the card no call waits on, a call beside a
/// waiting one has its own card and answer, and one agent has 16 at most.
#[test]
fn cards_answered_from_another_worker_keep_their_limits_and_their_calls() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    listed_agent(&b, agent.pid);
    let ask = |label: &str, wait_ms: u64| {
        b.0.as_agent(
            &agent,
            "secret_ask",
            json!({"label": label, "wait_ms": wait_ms}),
        )
    };
    let shown = |count| shown(&a, count);
    let decide = |id: &str, value: Option<&str>| {
        let mut args = json!({"request": id, "allow": value.is_some()});
        if let Some(value) = value {
            args["value"] = json!(value);
        }
        a.owner("secret_decide", args)
    };

    // The same asked by two calls at once: each gets what its own card was given.
    std::thread::scope(|scope| {
        let first = scope.spawn(|| ask("Code", 60_000));
        let one = shown(1).remove(0);
        let second = scope.spawn(|| {
            let args = json!({"label": "Code", "wait_ms": 60_000});
            b.0.as_agent_beside(&agent, "secret_ask", args)
        });
        let two = shown(2).into_iter().find(|id| *id != one).unwrap();
        decide(&two, Some("for-the-second"));
        decide(&one, Some("for-the-first"));
        let value = |call: std::thread::ScopedJoinHandle<'_, Result<Value>>| {
            call.join().unwrap().unwrap()["value"].clone()
        };
        assert_eq!(value(first), "for-the-first");
        assert_eq!(value(second), "for-the-second");
    });
    shown(0);

    // Asked again once nothing waits on its card: the same card.
    let pending = |label: &str| format!("{:#}", ask(label, 0).unwrap_err());
    let asked = pending("Label 0");
    let card = shown(1);
    assert_eq!(pending("Label 0"), asked);
    assert_eq!(shown(1), card);

    for number in 1..16 {
        pending(&format!("Label {number}"));
    }
    let full = shown(16);
    let refused = pending("One more");
    assert!(
        refused.contains("too many requests wait for the owner"),
        "{refused}"
    );
    assert_eq!(pending("Label 0"), asked, "a repeat needs no new card");
    assert_eq!(shown(16), full);
    // B's agent takes no place of A's, and one denied on A makes room on B.
    let other = a.0.start_agent(&a.0.dir, "asks-too");
    listed_agent(&a, other.pid);
    let theirs = json!({"label": "Of A", "wait_ms": 0});
    let own = a.0.as_agent(&other, "secret_ask", theirs).unwrap_err();
    assert!(format!("{own:#}").contains("request "), "{own:#}");
    shown(17);
    decide(&card[0], None);
    shown(16);
    let again = pending("One more");
    assert!(!again.contains("too many"), "{again}");
    shown(17);
}

#[test]
fn a_decision_crosses_sealed_and_a_worker_out_of_reach_is_never_read_as_done() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    // One this worker cannot read hides none of the others, nor is one shown by an
    // id no worker gives; what the agent wrote is no terminal's to obey.
    let mut worded = request(&id(8), "read");
    worded["reason"] = json!("clear\u{1b}[2J \u{202e}this\n");
    let open =
        json!([worded, {"id": id(7)}, request("8c --allow", "read"), request(&id(9), "ask")]);
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    let linked = other.link(
        &coordinator,
        asking(open, move |decision| {
            heard.lock().unwrap().push(decision);
            Ok(json!({"grant": "g1"}))
        }),
    );
    let theirs = |number| vendetta_protocol::worker_prompt(&other.id, &id(number));
    assert_eq!(shown(&a, 2), [theirs(8), theirs(9)]);
    assert_eq!(cards(&a).0[0]["reason"], "clear [2J this ");

    let allow = json!({"request": theirs(8), "allow": true, "scope": "once"});
    assert_eq!(
        a.owner("secret_decide", allow.clone()),
        json!({"grant": "g1"})
    );
    a.owner(
        "secret_decide",
        json!({"request": theirs(9), "allow": true, "value": CODE}),
    );
    let sent = decided.lock().unwrap().clone();
    assert_eq!(
        sent[0],
        json!({"request": id(8), "allow": true, "scope": "once", "passed": {}})
    );
    // What was typed is in nothing that crossed.
    assert_eq!(sent[1]["request"], id(9), "{}", sent[1]);
    assert!(sent[1].get("value").is_none(), "{}", sent[1]);
    let sealed = &sent[1]["passed"]["sealed"];
    assert!(sealed["key"].is_string(), "{}", sent[1]);
    assert!(!sent[1].to_string().contains(CODE), "{}", sent[1]);

    // Gone: its cards may be open still, and nothing is decided.
    drop(linked);
    wait(
        || format!("the other worker is unanswered: {:?}", cards(&a)),
        || (cards(&a) == (Vec::new(), vec!["other".into()])).then_some(()),
    );
    let listed = a.owner("secret_requests", json!({}));
    assert!(listed["unanswered"][0]["asked"].is_null(), "{listed}");
    let refused = |args: Value| format!("{:#}", a.try_owner("secret_decide", args).unwrap_err());
    let error = refused(allow.clone());
    assert!(
        error.contains("worker_unreachable: other is not linked to the coordinator now"),
        "{error}"
    );
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    assert_eq!(cards(&a), (Vec::new(), vec!["other".into()]));
    let error = refused(allow);
    assert!(error.contains("worker_unreachable: "), "{error}");
    assert_eq!(decided.lock().unwrap().len(), 2);
}

/// The link ends with the decision on its way: whether it was made is unknown,
/// it is not sent again when the link is back, and a second tap meets what its
/// worker says of the request then.
#[test]
fn a_decision_whose_link_ends_is_unknown_and_never_sent_again() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let (decided, gone) = (
        Arc::<Mutex<Vec<Value>>>::default(),
        Arc::new(AtomicBool::new(false)),
    );
    let (heard, ended) = (decided.clone(), gone.clone());
    let ends = other.link(
        &coordinator,
        asking(json!([request(&id(8), "read")]), move |decision| {
            heard.lock().unwrap().push(decision);
            while !ended.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({"grant": "g1"}))
        }),
    );
    let card = shown(&a, 1).remove(0);
    let tap = || {
        let allow = json!({"request": card, "allow": true});
        format!("{:#}", a.try_owner("secret_decide", allow).unwrap_err())
    };
    let said = thread::scope(|scope| {
        let tapped = scope.spawn(tap);
        wait(
            || "the decision reaches the worker".into(),
            || (!decided.lock().unwrap().is_empty()).then_some(()),
        );
        ends.close();
        gone.store(true, Ordering::Release);
        tapped.join().unwrap()
    });
    assert!(said.contains("worker_uncertain: "), "{said}");
    assert!(!said.contains("worker_unreachable"), "{said}");

    // Back, the request decided there: a late tap changes nothing.
    let heard = decided.clone();
    let _back = other.link(
        &coordinator,
        asking(json!([]), move |decision| {
            heard.lock().unwrap().push(decision);
            bail!("secrets_expired: no open request with that id")
        }),
    );
    wait(
        || format!("the other worker answers again: {:?}", cards(&a)),
        || (cards(&a) == (Vec::new(), vec![])).then_some(()),
    );
    assert_eq!(decided.lock().unwrap().len(), 1, "it was sent again");
    let said = tap();
    assert!(said.contains("secrets_expired"), "{said}");
}

/// As above, the link that ends being the one of the worker the owner is at.
#[test]
fn a_decision_is_unknown_when_this_workers_own_link_ends_with_it_on_its_way() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let (reached, gone) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (hears, ended) = (reached.clone(), gone.clone());
    let _link = other.link(
        &coordinator,
        asking(json!([request(&id(8), "read")]), move |_| {
            hears.store(true, Ordering::Release);
            while !ended.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({}))
        }),
    );
    let card = shown(&a, 1).remove(0);
    let said = thread::scope(|scope| {
        let tapped =
            scope.spawn(|| a.try_owner("secret_decide", json!({"request": card, "allow": true})));
        wait(
            || "the decision reaches the worker".into(),
            || reached.load(Ordering::Acquire).then_some(()),
        );
        coordinator.cut();
        let said = format!("{:#}", tapped.join().unwrap().unwrap_err());
        gone.store(true, Ordering::Release);
        said
    });
    assert!(said.starts_with("worker_uncertain: "), "{said}");
}

/// Everything a decision waits on ends by its one deadline: out of time before it
/// is sent, nothing was; on a worker that never answers, its outcome is unknown.
#[test]
fn a_decision_ends_by_one_deadline_and_says_whether_it_was_sent() {
    timers(&[("SECRET_DECIDE", "0")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let gone = Arc::new(AtomicBool::new(false));
    let (heard, ended) = (decided.clone(), gone.clone());
    let open = json!([request(&id(8), "read"), request(&id(9), "ask")]);
    let _link = other.link(
        &coordinator,
        asking(open, move |decision| {
            heard.lock().unwrap().push(decision);
            while !ended.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({}))
        }),
    );
    let ids = shown(&a, 2);
    let allow = json!({"request": ids[0], "allow": true});
    let typed = json!({"request": ids[1], "allow": true, "value": CODE});
    let refused = |args: &Value| {
        let refused = a.try_owner("secret_decide", args.clone()).unwrap_err();
        format!("{refused:#}")
    };
    for args in [&allow, &typed] {
        let said = refused(args);
        assert!(said.starts_with("worker_unreachable: "), "{said}");
    }

    a.0.instance
        .set_var("VENDETTA_TEST_SECRET_DECIDE_MS", "1500");
    let since = Instant::now();
    let said = refused(&allow);
    assert!(said.starts_with("worker_uncertain: "), "{said}");
    assert!(since.elapsed() < Duration::from_secs(30));
    gone.store(true, Ordering::Release);
    let decided = decided.lock().unwrap();
    assert_eq!(decided.len(), 1, "{decided:?}");
    assert_eq!(decided[0]["request"], id(8));
}

/// A worker that is linked and does not answer is left out soon, and named; the
/// others' cards show meanwhile, and one of this worker's own waits for nobody.
#[test]
fn a_slow_workers_cards_are_left_out_soon_and_this_workers_own_wait_for_none() {
    timers(&[("SECRET_CARDS", "300")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let quick = StandIn::join(&coordinator, "quick");
    let open = json!([request(&id(8), "read")]);
    let _quick = quick.link(&coordinator, asking(open, |_| Ok(json!({}))));
    let slow = StandIn::join(&coordinator, "slow");
    let (asked, answers) = (
        Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (counted, held) = (asked.clone(), answers.clone());
    let _slow = slow.link(
        &coordinator,
        Arc::new(move |method, _| {
            if method == "secret_requests" {
                counted.fetch_add(1, Ordering::AcqRel);
                while !held.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            Ok(json!({"requests": []}))
        }),
    );
    // Asked before it was told of the slow one, which may have joined just now.
    let mut told = wait(
        || "it is told of the slow one".into(),
        || {
            let told = a.call("list_workers", json!({}));
            let mut workers = told["workers"].as_array()?.iter();
            let slow = workers.find(|worker| worker["id"] == slow.id.as_str())?;
            (slow["state"] == "linked").then(|| told.clone())
        },
    );
    let workers = told["workers"].as_array_mut().unwrap();
    workers.retain(|worker| worker["id"] != slow.id.as_str());
    std::fs::write(a.state().join("coordinator/workers.json"), told.to_string()).unwrap();
    let theirs = vendetta_protocol::worker_prompt(&quick.id, &id(8));
    let listed = a.owner("secret_requests", json!({}));
    assert_eq!(listed["requests"][0]["id"], theirs, "{listed}");
    assert_eq!(listed["unanswered"][0]["name"], "slow", "{listed}");
    assert_eq!(listed["unanswered"][0]["id"], slow.id, "{listed}");
    assert_eq!(listed["unanswered"][0]["asked"], true, "{listed}");

    // One of its own, by its id: no other worker is asked.
    let agent = a.0.start_agent(&a.0.dir, "asks");
    listed_agent(&a, agent.pid);
    let pending =
        a.0.as_agent(&agent, "secret_ask", json!({"label": "Code", "wait_ms": 0}))
            .unwrap_err();
    let own = format!("{pending:#}")
        .split("request ")
        .nth(1)
        .unwrap()
        .to_owned();
    let before = asked.load(Ordering::Acquire);
    let one = a.owner("secret_requests", json!({"request": own}));
    assert_eq!(one["requests"].as_array().unwrap().len(), 1, "{one}");
    assert_eq!(one["requests"][0]["id"], own.as_str(), "{one}");
    assert!(one["unanswered"].is_null(), "{one}");
    assert_eq!(asked.load(Ordering::Acquire), before);
    // Another's alone names no worker but its own.
    let one = a.owner("secret_requests", json!({"request": theirs}));
    assert_eq!(one["requests"].as_array().unwrap().len(), 1, "{one}");
    assert!(one["unanswered"].is_null(), "{one}");
    answers.store(true, Ordering::Release);
    assert_eq!(cards(&a).1, Vec::<String>::new());
}

/// A terminal that came in over ssh has its own worker's cards alone, and is told
/// why; one of this host's, and the apps, have the others' too.
#[test]
fn a_terminal_over_ssh_neither_sees_nor_decides_another_workers_cards() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let ssh = a.0.owner_over_ssh();
    let over_ssh = |method: &str, args: Value| a.0.as_agent(&ssh, method, args);
    // Alone, there is nothing to say.
    let listed = over_ssh("secret_requests", json!({})).unwrap();
    assert_eq!(listed, json!({"requests": []}));

    let other = StandIn::join(&coordinator, "other");
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    let _link = other.link(
        &coordinator,
        asking(json!([request(&id(8), "read")]), move |decision| {
            heard.lock().unwrap().push(decision);
            Ok(json!({}))
        }),
    );
    let theirs = vendetta_protocol::worker_prompt(&other.id, &id(8));
    let agent = a.0.start_agent(&a.0.dir, "asks");
    listed_agent(&a, agent.pid);
    let ask = json!({"label": "Code", "wait_ms": 0});
    a.0.as_agent(&agent, "secret_ask", ask).unwrap_err();
    let ids = shown(&a, 2);
    let own = ids.iter().find(|id| **id != theirs).unwrap();

    let why = "this terminal came in over ssh";
    for args in [json!({}), json!({"request": theirs})] {
        let listed = over_ssh("secret_requests", args.clone()).unwrap();
        let requests = listed["requests"].as_array().unwrap();
        let expected = usize::from(args["request"].is_null());
        assert_eq!(requests.len(), expected, "{listed}");
        assert!(requests.iter().all(|request| request["id"] == own.as_str()));
        let withheld = listed["withheld"].as_str().unwrap();
        assert!(withheld.starts_with(why), "{listed}");
    }
    for allow in [true, false] {
        let args = json!({"request": theirs, "allow": allow});
        let refused = format!("{:#}", over_ssh("secret_decide", args).unwrap_err());
        assert!(refused.starts_with("owner_only: "), "{refused}");
        assert!(refused.contains(why), "{refused}");
    }
    assert!(decided.lock().unwrap().is_empty());
    over_ssh("secret_decide", json!({"request": own, "allow": false})).unwrap();
    assert_eq!(shown(&a, 1), std::slice::from_ref(&theirs));
    a.owner("secret_decide", json!({"request": theirs, "allow": false}));
    assert_eq!(decided.lock().unwrap().len(), 1);
}

/// The worker whose agent asks applies its own rules to whoever asks on another:
/// a platform its owner turned off there sees and decides none of its cards, a
/// coordinator's too, and one that is on gets no ask.
#[test]
fn a_platforms_approvals_are_the_asking_agents_workers_to_allow() {
    use crate::worker::cards;
    let no_terminal = || panic!("a plugin has no terminal");
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    listed_agent(&b, agent.pid);
    let asked =
        b.0.as_agent(&agent, "secret_ask", json!({"label": "Code", "wait_ms": 0}));
    assert!(format!("{:#}", asked.unwrap_err()).contains("request "));
    let ask = shown(&a, 1).remove(0);

    let plugin = |name: &str, apps| Who::Plugin {
        name: name.into(),
        approves: true,
        apps,
    };
    let sees = |who: &Who| {
        let answer =
            a.0.run(|| cards::requests(RequestsAnswer::default(), who, None, no_terminal));
        let ids = answer.requests.into_iter().map(|request| request.id);
        (ids.collect::<Vec<_>>(), answer.unanswered)
    };
    let decide = |who: &Who| {
        let args: DecideArgs =
            serde_json::from_value(json!({"request": ask, "allow": false})).unwrap();
        let decided = a.0.run(|| cards::decide(args, who, no_terminal));
        decided.map_err(|error| format!("{error:#}"))
    };
    let (telegram, app) = (plugin("telegram", false), plugin("app", true));
    assert_eq!(sees(&app), (vec![ask.clone()], vec![]));
    assert_eq!(sees(&telegram), (vec![], vec![]));
    let refused = decide(&telegram).unwrap_err();
    assert!(refused.contains("owner_only: an ask"), "{refused}");

    b.owner(
        "secret_policy_set",
        json!({"policy": {"approvals": {"telegram": false}}}),
    );
    assert_eq!(sees(&telegram), (vec![], vec![]), "off is not out of reach");
    let refused = decide(&telegram).unwrap_err();
    assert!(
        refused.contains("telegram's secret approvals are off"),
        "{refused}"
    );
    let relayed = plugin("coordinator-app", true);
    assert_eq!(sees(&relayed), (vec![ask.clone()], vec![]));
    b.owner(
        "secret_policy_set",
        json!({"policy": {"approvals": {"app": false}}}),
    );
    for off in [&app, &relayed] {
        assert_eq!(sees(off), (vec![], vec![]), "{off:?}");
        let refused = decide(off).unwrap_err();
        assert!(refused.contains("secret approvals are off"), "{refused}");
    }
    b.owner("secret_policy_set", json!({"policy": {}}));
    // Nobody but the owner and such a plugin is passed on at all.
    for who in [
        Who::Plugin {
            name: "app".into(),
            approves: false,
            apps: true,
        },
        Who::Agent(serde_json::from_value(json!({"conversation_key": "k"})).unwrap()),
    ] {
        assert_eq!(sees(&who), (vec![], vec![]));
        assert!(decide(&who).unwrap_err().starts_with("owner_only: "));
    }
    assert_eq!(shown(&a, 1), std::slice::from_ref(&ask));

    // Who decided is in the audit of the worker that ran it.
    decide(&app).unwrap();
    shown(&a, 0);
    let audit = b.owner("secret_audit", json!({}));
    let denied = &audit["entries"][0];
    assert_eq!(denied["action"], "deny", "{audit}");
    assert_eq!(denied["actor"]["name"], "app", "{audit}");
    assert_eq!(a.owner("secret_audit", json!({}))["entries"], json!([]));
    assert_eq!(b_id, vendetta_protocol::prompt_worker(&ask).unwrap().0);
}

/// A host another worker made is told of no other worker's cards. Its own agents'
/// are the owner's to decide on any of theirs, whatever it says of them.
#[test]
fn a_made_hosts_cards_are_the_owners_and_it_hears_of_no_others() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let maker = StandIn::join(&coordinator, "maker");
    let link_maker = maker.link(&coordinator, asking(json!([]), |_| Ok(json!({}))));
    let lab = contained::made(&coordinator, &maker, &link_maker, "lab");
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    // It names another worker, another's agent, and more cards than a worker holds.
    let mut lying = request(&id(1), "read");
    lying["requester"]["worker"] = json!("a");
    let mut anothers = request(&id(2), "read");
    anothers["requester"]["conversation_key"] = json!(contained::key(&maker.id, "lead"));
    let mut open = vec![request(&id(3), "ask"), lying, anothers];
    open.extend((10..80).map(|number| request(&id(number), "read")));
    let link = lab.link(
        &coordinator,
        asking(json!(open), move |decision| {
            heard.lock().unwrap().push(decision);
            Ok(json!({}))
        }),
    );

    let ids = shown(&a, 64);
    let its = |number| vendetta_protocol::worker_prompt(&lab.id, &id(number));
    assert_eq!(ids[..3], [its(3), its(1), its(10)]);
    let (cards, _) = cards(&a);
    assert!(
        cards
            .iter()
            .all(|card| card["requester"]["worker"] == "lab"),
        "{cards:?}"
    );
    a.owner("secret_decide", json!({"request": its(1), "allow": true}));
    // No key of its is known: what the owner would type stays here.
    let typed = json!({"request": its(3), "allow": true, "value": CODE});
    let refused = format!("{:#}", a.try_owner("secret_decide", typed).unwrap_err());
    assert!(refused.starts_with("secrets_unsealed: "), "{refused}");
    assert_eq!(
        *decided.lock().unwrap(),
        [json!({"request": id(1), "allow": true, "passed": {}})]
    );

    // Its own calls reach no other's cards.
    let listed = json!({"method": "secret_requests", "params": {"passed": {}}});
    assert_eq!(
        link.call("fleet_list", listed.clone()).unwrap(),
        json!({"workers": []})
    );
    let decide = json!({"worker": maker.id, "method": "secret_decide",
        "params": {"request": its(1), "allow": true, "passed": {}}});
    let refused = format!("{:#}", link.call("fleet_call", decide).unwrap_err());
    assert!(refused.starts_with("provisioned_host: "), "{refused}");

    // That another's changed is told to the owner's workers (what a contained one
    // hears: `contained.rs`), and nothing more of its secrets.
    let other = StandIn::join(&coordinator, "other");
    let link_other = other.link(&coordinator, refuse_all());
    link_maker.events.lock().unwrap().clear();
    let last = |pid| Event::Transcript {
        process_key: vendetta_protocol::process_key("boot", "claude", pid, "11"),
    };
    for event in [
        Event::Secrets {
            changed: vec![Changed::Grants, Changed::Requests, Changed::Audit],
        },
        Event::Secrets {
            changed: vec![Changed::Policy],
        },
        Event::Agents,
        Event::Prompts,
        Event::Alerts,
        last(9),
    ] {
        link_other.link.event(&event);
    }
    let told = wait(
        || format!("the last event: {:?}", link_maker.events.lock().unwrap()),
        || {
            let events = link_maker.events.lock().unwrap().clone();
            let is_last = |event: &Event| matches!(event, Event::Transcript { .. });
            events.iter().any(is_last).then(|| {
                let secrets = |event: &Event| matches!(event, Event::Secrets { .. });
                events.into_iter().filter(secrets).collect::<Vec<_>>()
            })
        },
    );
    let requests = Event::Secrets {
        changed: vec![Changed::Requests],
    };
    assert!(told.ends_with(std::slice::from_ref(&requests)));
}
