//! The coordinator's plugins while the worker that answers the rest for them drops off, flaps or
//! hangs: the rest moves to another worker, the lists stay, and the plugin goes on.

use super::app_delete::BRIDGE;
use super::*;
use vendetta_protocol_rt::{Client, Heartbeat, Kept};

/// The worker that answers the rest of `client`'s calls, by the name it has itself.
fn relayed_to(client: &Client) -> Option<String> {
    let status = client.call_timeout("coordinator_status", json!({}), Duration::from_secs(15));
    status.ok()?["worker_name"].as_str().map(str::to_owned)
}

#[test]
fn a_worker_whose_link_drops_flaps_or_hangs_ends_no_plugin_of_the_coordinators() {
    timers(&[("RELAY_HELLO", "300"), ("ADOPT_DEVICES", "0")]);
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
    // Dropped, then back: a connection made while it is away stays with B, and one
    // made with A linked again goes to B too, as all of a plugin's do.
    for _ in 0..2 {
        coordinator.cut();
        on(&mut kept, "b");
        coordinator.restore();
        a.0.linked_to(&coordinator.world, "a");
        on(&mut kept, "b");
        let fresh = Client::connect(&scratch.path().join("app.sock"), "app").unwrap();
        assert_eq!(relayed_to(&fresh).as_deref(), Some("b"));
        // Once none is open, the next goes to the Master's worker again.
        drop(fresh);
        kept.client().close();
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
