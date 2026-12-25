//! Hosts a worker makes, on the coordinator's side (once
//! `tests/coordinator_hosts.py`): a worker asks an invite for its own host
//! only, over its link; the host joining with it is the worker's, listed
//! and removed by it alone; the host makes no hosts, is sealed no synced
//! credential, and holds no lease; the owner reaches another worker's hosts
//! by its name (`at`), the coordinator passing on host calls only.

use super::*;
use base64::Engine;

#[test]
fn a_workers_host_is_its_own_and_contained() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let error = |result: Result<Value>| format!("{:#}", result.expect_err("refused"));
    let a = StandIn::join(&coordinator, "a");
    let c = StandIn::join(&coordinator, "c");
    let b = Worker::start("b", "icons = \"text\"\n");
    b.join(&coordinator, "b");
    let (link_a, link_c) = (
        a.link(&coordinator, refuse_all()),
        c.link(&coordinator, refuse_all()),
    );

    // A worker asks an invite for its own host only, over its link.
    let other = error(link_a.call(
        "coordinator_invite_for",
        json!({"name": "lab", "provisioned_by": c.id}),
    ));
    assert!(other.contains("own host"), "{other}");
    let code = link_a
        .call(
            "coordinator_invite_for",
            json!({"name": "lab", "provisioned_by": a.id}),
        )
        .unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    coordinator
        .world
        .call(
            "coordinator_invite_for",
            json!({"name": "x", "provisioned_by": a.id}),
        )
        .expect_err("the coordinator's own socket served it");

    // The host joins with it, under the invite's name, and is A's.
    let lab = StandIn::join_with(&coordinator, &code, "other");
    let listed = |link: &Linked| -> Vec<(String, String)> {
        link.call("coordinator_provisioned", json!({})).unwrap()["workers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|worker| {
                (
                    worker["id"].as_str().unwrap().into(),
                    worker["name"].as_str().unwrap().into(),
                )
            })
            .collect()
    };
    assert_eq!(listed(&link_a), [(lab.id.clone(), "lab".to_owned())]);
    assert_eq!(listed(&link_c), Vec::new());
    link_c
        .call("coordinator_remove_provisioned", json!({"id": lab.id}))
        .expect_err("C removed A's host");

    // Contained: it makes no hosts, holds no lease, and is sealed no credential.
    let link_lab = lab.link(&coordinator, refuse_all());
    let nested = error(link_lab.call(
        "coordinator_invite_for",
        json!({"name": "deeper", "provisioned_by": lab.id}),
    ));
    assert!(nested.starts_with("provisioned_host"), "{nested}");
    // Nor sets a worker's icon, which the owner's own workers pass on from the admin's devices.
    let icon = error(link_lab.call("worker_set_icon", json!({"id": a.id, "icon": "cloud"})));
    assert!(icon.starts_with("admin_only"), "{icon}");
    // Nor reads files across the coordinator from a worker's agents (`owner_only`).
    let target_inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let target_key = vendetta_protocol::worker_key(&a.id, &target_inner).unwrap();
    let fleet_file = error(link_lab.call(
        "fleet_call",
        json!({
            "key": target_key,
            "method": "read_agent_file",
            "params": {"id": "any", "anchor": "x", "path": "/etc/passwd"},
        }),
    ));
    assert!(fleet_file.starts_with("owner_only"), "{fleet_file}");
    // Nor runs anything on a worker by its name.
    for method in vendetta_protocol::reach::at_a_worker() {
        let refused = error(link_lab.call(
            "fleet_host",
            json!({"worker": "a", "method": method, "params": {}}),
        ));
        assert!(refused.starts_with("owner_only"), "{method}: {refused}");
    }
    link_a
        .call("worker_set_icon", json!({"id": a.id, "icon": "cloud"}))
        .unwrap();
    let lease = link_lab
        .call("lease_acquire", json!({"job": "forges"}))
        .unwrap();
    assert_ne!(lease["holder"], lab.id.as_str(), "{lease}");
    let value = format!("fixture-credential-{}-Hq3Lm8", std::process::id());
    b.owner(
        "credential_sync",
        json!({"name": "fixture", "value": base64::engine::general_purpose::STANDARD.encode(&value)}),
    );
    let stored_path = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("credentials/fixture.json");
    let stored: Value = wait(
        || "the credential was not synced".into(),
        || {
            std::fs::read(&stored_path)
                .ok()
                .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        },
    );
    assert!(stored["keys"].get(&lab.id).is_none(), "{stored}");
    let listed = b.owner("credential_list", json!({}))["credentials"][0].clone();
    assert!(
        !listed["pending"]
            .as_array()
            .unwrap()
            .contains(&json!(lab.id)),
        "{listed}"
    );
    let mut rewrapped = stored.clone();
    rewrapped["version"] = json!(stored["version"].as_u64().unwrap() + 1);
    let some_key = stored["keys"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    rewrapped["keys"][&lab.id] = some_key;
    let put = error(link_a.call("credential_put", json!({"credential": rewrapped})));
    assert!(put.starts_with("provisioned_host"), "{put}");
    let after: Value = serde_json::from_slice(&std::fs::read(&stored_path).unwrap()).unwrap();
    assert_eq!(after, stored);

    // The owner on B reaches E's hosts by name; nothing else passes.
    let e = Worker::start("e", "icons = \"text\"\n");
    let hosts = e.state().join("hosts");
    std::fs::create_dir_all(&hosts).unwrap();
    std::fs::write(
        hosts.join("made.json"),
        json!({"box": {"kind": "microvm", "cpus": 2, "memory": "2g", "disk": "20G", "created_ms": 1}}).to_string(),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    for (path, mode) in [(&hosts, 0o700), (&hosts.join("made.json"), 0o600)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    e.join(&coordinator, "e");
    assert_eq!(b.owner("host_list", json!({}))["hosts"], json!([]));
    let last = std::cell::RefCell::new(String::new());
    let there = wait(
        || format!("B could not reach E's hosts: {}", last.borrow()),
        || {
            b.try_owner("host_list", json!({"at": "e"}))
                .map_err(|error| *last.borrow_mut() = format!("{error:#}"))
                .ok()
        },
    );
    let shown: Vec<(&Value, &Value, &Value)> = there["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| (&host["name"], &host["kind"], &host["state"]))
        .collect();
    assert_eq!(
        shown,
        [(&json!("box"), &json!("microvm"), &json!("missing"))],
        "{there}"
    );
    assert_eq!(b.owner("jobs", json!({"at": "e"})), json!({"jobs": []}));
    let gone = error(b.try_owner("host_start", json!({"name": "nothere", "at": "e"})));
    assert!(gone.contains("nothere"), "{gone}");
    let unknown = error(b.try_owner("host_list", json!({"at": "nobody"})));
    assert!(unknown.contains("worker_unreachable"), "{unknown}");
    // The coordinator passes on host calls only.
    let other = error(link_c.call(
        "fleet_host",
        json!({"worker": "e", "method": "list_agents", "params": {}}),
    ));
    assert!(
        other.contains("Not a call for a worker by its name"),
        "{other}"
    );

    // A removes the host it made.
    assert_eq!(
        link_a
            .call("coordinator_remove_provisioned", json!({"id": lab.id}))
            .unwrap(),
        json!({})
    );
    assert_eq!(listed_after(&link_a), Vec::<Value>::new());
}

fn listed_after(link: &Linked) -> Vec<Value> {
    link.call("coordinator_provisioned", json!({})).unwrap()["workers"]
        .as_array()
        .unwrap()
        .clone()
}
