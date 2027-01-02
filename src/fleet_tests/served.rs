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
pub(super) fn bridged(dir: &std::path::Path, plugin: &str) -> (Coordinator, PathBuf) {
    bridged_until(dir, plugin, None)
}

/// As [`bridged`]; told to end, the plugin does once `ends` is there.
pub(super) fn bridged_until(
    dir: &std::path::Path,
    plugin: &str,
    ends: Option<&std::path::Path>,
) -> (Coordinator, PathBuf) {
    let (toml, socket) = bridge(dir, plugin, ends);
    (Coordinator::start(&of_coordinator(&toml)), socket)
}

/// `toml` as a coordinator's file has it: its app is `[app]`.
pub(super) fn of_coordinator(toml: &str) -> String {
    toml.replace("[plugins.app]", "[app]")
}

/// The table of a worker's `plugin` that is [`bridged`], and its socket.
pub(super) fn bridge(
    dir: &std::path::Path,
    plugin: &str,
    ends: Option<&std::path::Path>,
) -> (String, PathBuf) {
    let (bridge, socket) = (dir.join("bridge.py"), dir.join("plugin.sock"));
    let ends = ends.map(|ends| {
        let wait =
            format!("import signal, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n{BRIDGE}");
        let until = format!("while not os.path.exists({ends:?}): time.sleep(0.01)\nos._exit(0)");
        wait.replace("os._exit(0)", &until)
    });
    std::fs::write(&bridge, ends.as_deref().unwrap_or(BRIDGE)).unwrap();
    let extra = match plugin {
        "ntfy" => "url = \"https://ntfy.invalid/topic\"\n",
        _ => "",
    };
    let toml = format!(
        "[plugins.{plugin}]\ncommand = [\"python3\", {:?}, {:?}]\n{extra}",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    );
    (toml, socket)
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
    // As one that reads its token is, before the first post.
    drop(connect(&socket, "ntfy"));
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
        // On a connection of its own: it waits for an answer, and what is asked after it on one waits too.
        let own = || Client::connect(&vendetta_protocol_rt::socket_path()?, "test");
        let own = a.0.run(own).unwrap();
        let test =
            vendetta_instance::scoped(scope, move || own.call("test_notification", json!({})));
        wait(
            || "A keeps no alert while the coordinator is away".into(),
            || {
                let kept = a.call("notifications", json!({}));
                (kept["notifications"].as_array()?.len() == 2).then_some(())
            },
        );
        coordinator.restore();
        let ntfy = connect(&socket, "ntfy");
        // As ntfy does: A may not know yet that the one before ended, and its test waits for an answer.
        ntfy.call("deliver_notifications", json!({})).unwrap();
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
        test.join().unwrap().unwrap();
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

#[test]
fn a_slow_computer_holds_up_no_others_alerts_and_one_that_refuses_is_not_asked_at_every_read() {
    use std::sync::{atomic::AtomicUsize, mpsc};
    timers(&[("COORDINATOR_POLL", "200"), ("ADOPT_DEVICES", "0")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "ntfy");
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let asked: [Arc<AtomicUsize>; 2] = Default::default();
    let answer = |at: usize, deliver: Box<dyn Fn() -> Result<Value> + Send + Sync>| -> Answer {
        let asked = asked[at].clone();
        Arc::new(move |method, _| match method {
            "hello" => Ok(
                json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
                "build": {"version": "0"}}),
            ),
            "deliver_notifications" => {
                asked.fetch_add(1, Ordering::SeqCst);
                deliver()
            }
            _ => bail!("Unknown method {method}"),
        })
    };
    let (slow, refuses) = (
        StandIn::join(&coordinator, "slow"),
        StandIn::join(&coordinator, "refuses"),
    );
    let _slow = slow.link(
        &coordinator,
        answer(
            0,
            Box::new(move || {
                let _ = released.lock().unwrap().recv();
                Ok(json!({}))
            }),
        ),
    );
    let _refuses = refuses.link(&coordinator, answer(1, Box::new(|| bail!("not now"))));
    let ntfy = connect(&socket, "ntfy");
    ntfy.call("deliver_notifications", json!({})).unwrap();
    // The slow one answers none of this.
    for _ in 0..5 {
        assert!(due(&ntfy).is_empty());
    }
    let asked = asked.map(|asked| asked.load(Ordering::SeqCst));
    assert_eq!(asked, [1, 1]);
    drop(release);
}
