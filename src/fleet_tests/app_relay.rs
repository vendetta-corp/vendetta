//! The coordinator's plugins while the worker that answers the rest for them drops off, flaps or
//! hangs: the rest moves to another worker and back, the lists stay, and the plugin goes on.

use super::app_delete::{BRIDGE, connect};
use super::*;
use vendetta_protocol_rt::{Client, Heartbeat, Kept};

/// The worker that answers the rest of `client`'s calls, by the name it has itself.
fn relayed_to(client: &Client) -> Option<String> {
    let status = client.call_timeout("coordinator_status", json!({}), Duration::from_secs(15));
    status.ok()?["worker_name"].as_str().map(str::to_owned)
}

#[test]
fn a_worker_whose_link_drops_flaps_or_hangs_ends_no_plugin_of_the_coordinators() {
    timers(&[
        ("RELAY_HELLO", "300"),
        // The test asks where it is all the time: thirty of these pass before it goes back all the same.
        ("RELAY_BACK", "10"),
        ("COORDINATOR_POLL", "200"),
        ("ADOPT_DEVICES", "0"),
    ]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "master_worker = \"a\"\n[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    let _agents = [
        a.0.start_agent(&a.0.dir, "relay-a"),
        b.0.start_agent(&b.0.dir, "relay-b"),
    ];
    // A, the Master's, dials through the relay the test cuts; B dials past it.
    a.join(&coordinator, "a");
    b.0.enroll(
        &coordinator.direct,
        &coordinator.invite("b"),
        Some("b"),
        &[],
    )
    .unwrap();
    b.0.linked_to(&coordinator.world, "b");
    wait(
        || "the coordinator starts its app".into(),
        || std::os::unix::net::UnixStream::connect(&socket).ok(),
    );

    // As the coordinator starts its plugins.
    let plugin = vendetta_instance::Instance::new("relayed plugin");
    plugin.set_var(vendetta_protocol_rt::COORDINATOR_PLUGIN_ENV, "1");
    let _entered = plugin.enter();
    let heartbeat = Heartbeat::new("a relayed plugin", Duration::from_secs(60));
    let mut kept = Kept::start(socket, "app", |_| Ok(())).unwrap();
    let on = |kept: &mut Kept, name: &str| {
        wait(
            || format!("the plugin is relayed to {name}"),
            || {
                assert!(kept.running(&heartbeat).unwrap(), "the plugin ends");
                let client = kept.client();
                (!client.closed() && relayed_to(client).as_deref() == Some(name)).then_some(())
            },
        );
    };
    on(&mut kept, "a");
    // Dropped, then back: the plugin goes to B, and to the Master's worker again by itself.
    for _ in 0..2 {
        coordinator.cut();
        on(&mut kept, "b");
        coordinator.restore();
        a.0.linked_to(&coordinator.world, "a");
        on(&mut kept, "a");
    }
    // Hung with its link open, it holds up a new connection no longer than one hello.
    coordinator.hold(true);
    // Several at once wait side by side, and all go to one worker.
    let together: Vec<_> = (0..4)
        .map(|_| {
            let socket = scratch.path().join("app.sock");
            vendetta_instance::spawn(move || Client::connect(&socket, "app").unwrap())
        })
        .collect();
    for fresh in together {
        let fresh = fresh.join().unwrap();
        // The lists wait for no worker.
        let began = Instant::now();
        fresh.call("list_agents", json!({})).unwrap();
        assert!(began.elapsed() < Duration::from_millis(300));
        assert_eq!(relayed_to(&fresh).as_deref(), Some("b"));
    }
    for _ in 0..2 {
        let began = Instant::now();
        let fresh = Client::connect(&scratch.path().join("app.sock"), "app").unwrap();
        assert_eq!(relayed_to(&fresh).as_deref(), Some("b"));
        assert!(began.elapsed() < Duration::from_secs(15));
    }
    coordinator.hold(false);
}

/// The Master's worker takes the app back between two actions, never in one: a request under
/// way is answered where it runs, once, and a voice call keeps its connection.
#[test]
fn the_masters_worker_takes_the_app_back_once_nothing_is_under_way() {
    timers(&[
        ("RELAY_BACK", "50"),
        ("COORDINATOR_POLL", "50"),
        ("ADOPT_DEVICES", "0"),
    ]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = super::served::bridged(scratch.path(), "app");
    let ran: Arc<Mutex<Vec<&str>>> = Arc::default();
    let release = Arc::new(AtomicBool::new(false));
    let answers = |name: &'static str| -> Answer {
        let (ran, release) = (ran.clone(), release.clone());
        Arc::new(move |method, params| match method {
            "hello" => Ok(
                json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
                "build": {"version": "0"}}),
            ),
            "teams" if params["held"] == true => {
                ran.lock().unwrap().push(name);
                while !release.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(json!({"by": name}))
            }
            "teams" => Ok(json!({"by": name})),
            _ => bail!("{name} serves no {method}"),
        })
    };
    // Enrolled first, it is the Master's.
    let masters = StandIn::join(&coordinator, "masters");
    let other = StandIn::join(&coordinator, "other");
    let _other = other.link(&coordinator, answers("other"));
    let by = |app: &Client| app.call("teams", json!({})).unwrap()["by"].clone();
    // Its connection stays for all of a second, or ends.
    let stays = |app: &Client| while let Ok(Some(_)) = app.next_event(Duration::from_secs(1)) {};
    let ends = |app: &Client| wait(|| "the app leaves".into(), || app.closed().then_some(()));

    let (app, asks) = (connect(&socket), connect(&socket));
    assert_eq!((by(&app), by(&asks)), (json!("other"), json!("other")));
    let held = vendetta_instance::spawn(move || asks.call("teams", json!({"held": true})));
    wait(
        || "the request is under way".into(),
        || (!ran.lock().unwrap().is_empty()).then_some(()),
    );
    let link = masters.link(&coordinator, answers("masters"));
    stays(&app);
    assert!(!app.closed());
    release.store(true, Ordering::Release);
    assert_eq!(held.join().unwrap().unwrap()["by"], "other");
    ends(&app);
    let app = connect(&socket);
    assert_eq!(by(&app), "masters");
    assert_eq!(*ran.lock().unwrap(), ["other"]);

    // Away again, and back during a voice call.
    link.close();
    ends(&app);
    let app = connect(&socket);
    assert_eq!(by(&app), "other");
    let voice = |method: &str| {
        let args = json!({"call": "one", "max_seconds": 600});
        let call = json!({"service": "voice", "method": method, "args": args});
        // No worker here has a provider: the call to it is what counts.
        let _ = app.call("service_call", call);
    };
    voice("start");
    let _link = masters.link(&coordinator, answers("masters"));
    stays(&app);
    assert!(!app.closed());
    voice("stop");
    ends(&app);
    assert_eq!(by(&connect(&socket)), "masters");
}

/// Linked and heard, but leaving a hello unanswered or ending its channel, the Master's worker
/// is no better than the one the app is on: its connections stay until that worker takes them.
#[test]
fn a_masters_worker_that_takes_no_hello_leaves_the_app_where_it_is() {
    timers(&[
        ("RELAY_HELLO", "200"),
        ("RELAY_BACK", "50"),
        ("COORDINATOR_POLL", "50"),
        ("ADOPT_DEVICES", "0"),
    ]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = super::served::bridged(scratch.path(), "app");
    let answers = |name: &'static str| -> Answer {
        Arc::new(move |method, _| match method {
            "teams" => Ok(json!({"by": name})),
            "list_agents" => Ok(json!({"agents": []})),
            _ => bail!("{name} serves no {method}"),
        })
    };
    let masters = StandIn::join(&coordinator, "masters");
    let other = StandIn::join(&coordinator, "other");
    let _other = other.link(&coordinator, answers("other"));
    let by = |app: &Client| app.call("teams", json!({})).unwrap()["by"].clone();
    let app = connect(&socket);
    assert_eq!(by(&app), "other");
    masters.channels.lock().unwrap().0 = Channels::Leaves;
    let link = masters.link(&coordinator, answers("masters"));
    for does in [Channels::Leaves, Channels::Ends] {
        let before = {
            let mut channels = masters.channels.lock().unwrap();
            channels.0 = does;
            channels.1
        };
        // Asked again and again, each time it is heard once more, and never left for.
        wait(
            || "the Master's worker is asked".into(),
            || {
                link.tells();
                assert!(!app.closed());
                (masters.channels.lock().unwrap().1 >= before + 2).then_some(())
            },
        );
        link.tells();
        let _ = app.next_event(Duration::from_millis(500));
        assert!(!app.closed());
    }
    masters.channels.lock().unwrap().0 = Channels::Serves;
    wait(
        || "the app leaves".into(),
        || {
            link.tells();
            app.closed().then_some(())
        },
    );
    assert_eq!(by(&connect(&socket)), "masters");
}
