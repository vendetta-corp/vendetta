//! The coordinator's own ntfy and webhooks, answered by it: the alerts of every
//! computer, each sent once though the coordinator starts anew, and a hook's run
//! given to whichever computer is there.

use super::app_delete::BRIDGE;
use super::*;
use std::os::unix::net::UnixStream;
use vendetta_protocol::Topic;
use vendetta_protocol_rt::Client;

/// The coordinator with `plugin` a bridge at the socket returned: what connects
/// there is that plugin to it.
fn bridged(dir: &std::path::Path, plugin: &str) -> (Coordinator, PathBuf) {
    let (bridge, socket) = (dir.join("bridge.py"), dir.join("plugin.sock"));
    std::fs::write(&bridge, BRIDGE).unwrap();
    let extra = match plugin {
        "ntfy" => "url = \"https://ntfy.invalid/topic\"\n",
        _ => "",
    };
    let coordinator = Coordinator::start(&format!(
        "[plugins.{plugin}]\ncommand = [\"python3\", {:?}, {:?}]\n{extra}",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    (coordinator, socket)
}

fn connect(socket: &std::path::Path, plugin: &str) -> Client {
    wait(
        || format!("the coordinator serves its {plugin}"),
        || {
            UnixStream::connect(socket).ok()?;
            Client::connect(socket, plugin).ok()
        },
    )
}

/// What waits for ntfy: `(id, worker)`.
fn due(ntfy: &Client) -> Vec<(u64, String)> {
    let listed = ntfy.call("notifications", json!({})).unwrap();
    let listed = listed["notifications"].as_array().unwrap().iter();
    let due = listed.filter(|notice| notice["push"].is_object());
    due.map(|notice| {
        let worker = notice["worker"].as_str().unwrap().to_owned();
        (notice["id"].as_u64().unwrap(), worker)
    })
    .collect()
}

#[test]
fn every_computers_alerts_reach_the_coordinators_ntfy_once() {
    timers(&[("COORDINATOR_POLL", "200"), ("ADOPT_DEVICES", "0")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "ntfy");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    let (a_id, b_id) = (a.join(&coordinator, "a"), b.join(&coordinator, "b"));

    let ntfy = connect(&socket, "ntfy");
    ntfy.subscribe(&[Topic::Notifications, Topic::Resync])
        .unwrap();
    ntfy.call("deliver_notifications", json!({})).unwrap();
    // Nothing else on either reads alerts: ntfy has them kept.
    for (worker, id) in [(&a, &a_id), (&b, &b_id)] {
        let told = thread::scope(|scope| {
            let test =
                vendetta_instance::scoped(scope, || worker.call("test_notification", json!({})));
            let own = wait(
                || "its test alert is not listed".into(),
                || {
                    let _ = ntfy.next_event(Duration::from_millis(100));
                    due(&ntfy).into_iter().find(|(_, worker)| worker == id)
                },
            );
            // The number says whose it is, and which.
            let report = json!({"id": own.0, "delivered": true});
            ntfy.call("notification_delivered", report).unwrap();
            test.join().unwrap()
        });
        let delivered = json!({"deliveries": [{"plugin": "coordinator-ntfy", "delivered": true}]});
        assert_eq!(told, delivered);
    }
    // One started anew is given none of those again, and what came due while the
    // coordinator was away.
    drop(ntfy);
    coordinator.cut();
    let ntfy = thread::scope(|scope| {
        let test = vendetta_instance::scoped(scope, || a.call("test_notification", json!({})));
        wait(
            || "A keeps no alert while the coordinator is away".into(),
            || {
                let kept = a.call("notifications", json!({}));
                (kept["notifications"].as_array()?.len() == 2).then_some(())
            },
        );
        coordinator.restore();
        let ntfy = connect(&socket, "ntfy");
        let id = wait(
            || format!("due now: {:?}", due(&ntfy)),
            || match &due(&ntfy)[..] {
                [(id, worker)] if *worker == a_id => Some(*id),
                _ => None,
            },
        );
        ntfy.call(
            "notification_delivered",
            json!({"id": id, "delivered": true}),
        )
        .unwrap();
        test.join().unwrap();
        ntfy
    });
    // It has ntfy's calls alone.
    let refused = ntfy.call("list_agents", json!({})).unwrap_err().to_string();
    assert!(refused.contains("not served"), "{refused}");
}

#[test]
fn a_hooks_run_waits_for_a_computer_and_goes_to_the_next_one() {
    timers(&[("COORDINATOR_POLL", "200"), ("ADOPT_DEVICES", "0")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "webhooks");
    let answer = |name: &'static str| -> Answer {
        Arc::new(move |method, params| match method {
            "hello" => Ok(
                json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
                "build": {"version": "0"}}),
            ),
            "trigger_schedule" if params["id"] == "cut" => {
                bail!("coordinator_unreachable: this worker's link is down")
            }
            "trigger_schedule" => Ok(json!({"outcomes": [{"id": params["id"], "status": name}]})),
            _ => bail!("{name} serves no {method}"),
        })
    };
    let one = StandIn::join(&coordinator, "one");
    let two = StandIn::join(&coordinator, "two");
    let first = one.link(&coordinator, answer("one"));
    let second = two.link(&coordinator, answer("two"));
    let hooks = connect(&socket, "webhooks");
    let run = |id: &str| {
        let run = json!({"id": id, "source": "webhook", "name": "deploy", "run": "r1"});
        hooks
            .call("trigger_schedule", run)
            .map(|ran| ran["outcomes"][0]["status"].clone())
            .map_err(|error| format!("{error:#}"))
    };
    assert_eq!(run("nightly"), Ok(json!("one")));
    // What a worker could not finish may have run in part.
    let cut = run("cut").unwrap_err();
    assert!(cut.starts_with("worker_uncertain"), "{cut}");
    first.close();
    wait(
        || format!("{:?}", run("nightly")),
        || (run("nightly") == Ok(json!("two"))).then_some(()),
    );
    second.close();
    wait(
        || format!("{:?}", run("nightly")),
        || {
            let refused = run("nightly").err()?;
            refused.starts_with("coordinator_unreachable").then_some(())
        },
    );
}
