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
