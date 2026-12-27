//! What a worker knows of its fleet's workers (docs/app-protocol.md,
//! "Workers"): `list_workers` as the coordinator last said it, through a
//! link that is down too, and an icon set from a worker, kept by the
//! coordinator.

use super::*;

/// `worker`'s `list_workers` by name: `(name, state, icon)`.
fn workers(worker: &Worker) -> Vec<(String, String, Value)> {
    let mut listed: Vec<(String, String, Value)> =
        worker.call("list_workers", json!({}))["workers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|known| {
                (
                    known["name"].as_str().unwrap().to_owned(),
                    known["state"].as_str().unwrap().to_owned(),
                    known["icon"].clone(),
                )
            })
            .collect();
    listed.sort_by(|x, y| x.0.cmp(&y.0));
    listed
}

#[test]
fn a_worker_lists_the_fleets_workers_with_their_icons_while_its_link_is_down_too() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let (a, b) = thread::scope(|scope| {
        let a = scope.spawn(|| Worker::start("a", ""));
        let b = scope.spawn(|| Worker::start("b", ""));
        (a.join().unwrap(), b.join().unwrap())
    });
    // No coordinator: no workers, and nowhere to keep an icon.
    assert_eq!(a.call("list_workers", json!({})), json!({"workers": []}));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let both = |worker: &Worker, icon: Value| {
        wait(
            || format!("both linked, b's icon {icon}: {:?}", workers(worker)),
            || {
                (workers(worker)
                    == [
                        ("a".into(), "linked".into(), Value::Null),
                        ("b".into(), "linked".into(), icon.clone()),
                    ])
                .then_some(())
            },
        )
    };
    both(&a, Value::Null);

    // The owner picks b's icon from a: the coordinator keeps it, and every
    // worker hears it.
    let error = a
        .try_owner("worker_set_icon", json!({"id": b_id, "icon": "rocket"}))
        .unwrap_err();
    assert!(format!("{error:#}").contains("invalid icon"), "{error:#}");
    a.owner("worker_set_icon", json!({"id": b_id, "icon": "🦀"}));
    let kept = coordinator.call("list_workers", json!({}))["workers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|worker| worker["id"] == b_id && worker["icon"] == "🦀");
    assert!(kept, "the coordinator keeps it");
    both(&a, json!("🦀"));
    both(&b, json!("🦀"));

    // The coordinator down: a still lists b, by its icon, unreachable; and
    // an icon waits for the coordinator.
    coordinator.cut();
    wait(
        || format!("b unreachable from a: {:?}", workers(&a)),
        || {
            (workers(&a)
                == [
                    ("a".into(), "unreachable".into(), Value::Null),
                    ("b".into(), "unreachable".into(), json!("🦀")),
                ])
            .then_some(())
        },
    );
    let error = a
        .try_owner("worker_set_icon", json!({"id": b_id, "icon": "cloud"}))
        .unwrap_err();
    assert!(
        format!("{error:#}").starts_with("coordinator_unreachable:"),
        "{error:#}"
    );
    coordinator.restore();
    both(&a, json!("🦀"));
}

#[test]
fn a_worker_asks_again_for_a_list_of_workers_it_could_not_take() {
    timers(&[("COORDINATOR_POLL", "200"), ("WORKERS_AGAIN", "1000")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let icon = |worker: &Worker| -> Value {
        let listed = workers(worker);
        let b = listed.into_iter().find(|(name, ..)| name == "b");
        b.map_or(Value::Null, |(.., icon)| icon)
    };
    wait(
        || format!("a lists both: {:?}", workers(&a)),
        || (workers(&a).len() == 2).then_some(()),
    );
    // A folder where A keeps the list: the next one cannot be kept.
    let kept = a.state().join("coordinator/workers.json");
    std::fs::remove_file(&kept).unwrap();
    std::fs::create_dir_all(kept.join("in the way")).unwrap();
    b.owner("worker_set_icon", json!({"id": b_id, "icon": "🦀"}));
    wait(
        || "A's ask failed and waits to go again".into(),
        || {
            a.0.run(crate::worker::coordinator::workers_asked_again)
                .then_some(())
        },
    );
    // Nothing changes on the coordinator from here on.
    std::fs::remove_dir_all(&kept).unwrap();
    wait(
        || format!("a asks again: {:?}", workers(&a)),
        || (icon(&a) == json!("🦀")).then_some(()),
    );
}

/// A worker that never heard its coordinator's app address refuses that app's
/// page: it asks until it has it, not once per link.
#[test]
fn a_worker_asks_again_for_the_coordinators_app_address() {
    timers(&[("COORDINATOR_POLL", "200"), ("WORKERS_AGAIN", "1000")]);
    let coordinator = Coordinator::start(
        "[plugins.app]\ncommand = [\"cat\"]\npublic_url = \"wss://fleet-app.example/v1\"\n",
    );
    let a = Worker::start("a", "");
    // A folder where A keeps the address: its first answer is lost.
    let kept = a.state().join("coordinator/app.json");
    std::fs::create_dir_all(kept.join("in the way")).unwrap();
    a.join(&coordinator, "a");
    wait(
        || "A's ask failed and waits to go again".into(),
        || {
            a.0.run(crate::worker::coordinator::app_asked_again)
                .then_some(())
        },
    );
    std::fs::remove_dir_all(&kept).unwrap();
    wait(
        || "A has the address, still on its first link".into(),
        || {
            let told: Value = serde_json::from_slice(&std::fs::read(&kept).ok()?).ok()?;
            (told["app_url"] == "wss://fleet-app.example/v1").then_some(())
        },
    );
}

#[test]
fn requests_that_are_no_workers_link_keep_no_worker_from_joining() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let address = coordinator.direct.trim_start_matches("http://");
    // More than the connections it allows at once, so one counted twice as
    // it ends, or never, shows.
    for _ in 0..300 {
        // A browser's: closed with no answer.
        let mut stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: coordinator\r\n\r\n")
            .unwrap();
        stream.read_to_end(&mut Vec::new()).unwrap();
        // An app's, which dials another path.
        match tungstenite::connect(format!("ws://{address}/v1")) {
            Err(tungstenite::Error::Http(answer)) => assert_eq!(answer.status(), 404),
            other => panic!("{other:?}"),
        }
        // One that shakes hands and leaves before its first line.
        let (mut socket, _) = tungstenite::connect(format!("ws://{address}/v1/worker")).unwrap();
        socket.close(None).unwrap();
        while socket.read().is_ok() {}
    }
    let worker = Worker::start("a", "");
    worker.join(&coordinator, "a");
    wait(
        || format!("a linked: {:?}", workers(&worker)),
        || (workers(&worker) == [("a".into(), "linked".into(), Value::Null)]).then_some(()),
    );
}
