//! The owner's app devices and the hosts their workers make: the coordinator
//! lists no app address for such a host, takes no devices from it, and sends
//! it none, only which are revoked. Nor does it keep a release from one.

use super::*;

/// A paired device's record, as a worker's app keeps it.
fn device(id: &str, digit: &str) -> Value {
    json!({"id": id, "name": id, "token_sha256": digit.repeat(64), "created_ms": 1,
        "last_seen_ms": 1, "push": {"token": digit.repeat(64), "sandbox": true}})
}

/// Every device a link was sent.
fn devices_heard(link: &Linked) -> Vec<Value> {
    link.heard
        .0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|own| match own {
            Own::Devices { devices, .. } => devices.as_array().cloned(),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn a_made_host_has_no_part_in_the_apps_devices() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    // Named after the host: each round of the devices reaches the host first.
    let owner = StandIn::join(&coordinator, "owner");
    let owner_link = owner.link(&coordinator, refuse_all());
    let code = owner_link
        .call(
            "coordinator_invite_for",
            json!({"name": "lab", "provisioned_by": owner.id}),
        )
        .unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let lab = StandIn::join_with(&coordinator, &code, "other");
    let lab_link = lab.link(&coordinator, refuse_all());

    // Both tell devices; the call after it is answered once the line was read.
    for (link, told) in [
        (&lab_link, device("hosts", "b")),
        (&owner_link, device("phone", "a")),
    ] {
        link.link
            .send(&Line::Other(Own::Paired {
                devices: vec![told],
                web_push: None,
            }))
            .unwrap();
        link.call("list_workers", json!({})).unwrap();
    }
    let kept = coordinator
        .world
        .run(vendetta_coordinator::coordinator::plugins::state_home)
        .join("vendetta/notifications/app-devices.json");
    let kept: Value = serde_json::from_slice(&std::fs::read(kept).unwrap()).unwrap();
    let ids: Vec<&str> = kept["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| device["id"].as_str().unwrap())
        .collect();
    owner_link.heard(|own| match own {
        Own::Devices { devices, .. } => devices.to_string().contains("phone").then_some(()),
        _ => None,
    });
    // One revoked is told the host too: its app may hold it.
    coordinator
        .world
        .run(|| vendetta_coordinator::coordinator::plugins::revoke("phone"))
        .unwrap();
    lab_link.heard(|own| match own {
        Own::Devices { revoked, .. } => revoked.contains(&"a".repeat(64)).then_some(()),
        _ => None,
    });
    let host_heard = devices_heard(&lab_link);

    // Each names an app address, as a hello does.
    for (stand_in, url) in [
        (&owner, "wss://owner.example/v1"),
        (&lab, "wss://lab.example/v1"),
    ] {
        let welcome = stand_in.instance.run(|| {
            client::one_exchange(
                &coordinator.direct,
                Own::Hello(LinkHello {
                    worker_id: stand_in.id.clone(),
                    token: stand_in.token.clone(),
                    protocol: LINK_PROTOCOL,
                    version: "0".into(),
                    revision: None,
                    build: "stand-in".into(),
                    app_url: Some(url.into()),
                    master_harness: None,
                    master_logins: None,
                    plugins_state: None,
                }),
            )
        });
        assert!(matches!(welcome, Ok(Own::Welcome { .. })), "{welcome:?}");
    }
    // What the coordinator's app reads and gives the devices.
    let listed: Vec<(String, Option<String>)> = coordinator
        .world
        .workers()
        .unwrap()
        .into_iter()
        .map(|worker| (worker.name, worker.app_url))
        .collect();
    assert_eq!(
        (ids, host_heard, listed),
        (
            vec!["phone"],
            Vec::<Value>::new(),
            vec![
                ("lab".to_owned(), None),
                (
                    "owner".to_owned(),
                    Some("wss://owner.example/v1".to_owned())
                )
            ]
        ),
        "the devices kept, those the host was sent, and the addresses listed"
    );
}

/// Joins with `code` under a real identity key and uploads a release it
/// signed: what the coordinator answers.
fn publishes(coordinator: &Coordinator, code: &str, name: &str) -> Own {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    use vendetta_people::identity;
    use vendetta_protocol::rpc::coordinator::{Release, ReleaseManifest};
    let (_dir, instance) = crate::world::worker::folders(name);
    let _entered = instance.enter();
    let key = identity::key().unwrap();
    let joined = client::one_exchange(
        &coordinator.direct,
        Own::Join(Join {
            code: code.into(),
            name: name.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            tags: Vec::new(),
            version: "0".into(),
            revision: None,
            build: "stand-in".into(),
            identity_pub: identity::public(&key),
            seal_pub: STANDARD.encode([9; 32]),
        }),
    );
    let Ok(Own::Joined(Joined { worker_id, token })) = joined else {
        panic!("{name} did not join: {joined:?}");
    };
    let archive = name.as_bytes().to_vec();
    let manifest = ReleaseManifest {
        version: "0".into(),
        revision: Some("r1".into()),
        build: name.into(),
        triple: "x86_64-linux".into(),
        archive_sha256: format!("{:x}", Sha256::digest(&archive)),
        publisher: identity::public(&key),
        ..ReleaseManifest::default()
    };
    let signature = identity::sign(&key, &manifest.signed_bytes());
    let mut socket = client::dial(&coordinator.direct, WAIT).unwrap();
    serve::send(
        &mut socket,
        &Line::Other(Own::Upload {
            worker_id,
            token,
            release: Release {
                manifest,
                signature,
            },
        }),
    )
    .unwrap();
    // A refused upload may end before it is sent whole.
    let _ = socket.send(tungstenite::Message::binary(archive));
    let _ = serve::send(&mut socket, &Line::Other(Own::UploadEnd));
    client::answer(&mut socket, WAIT).unwrap()
}

#[test]
fn a_made_host_publishes_no_release() {
    let coordinator = Coordinator::start("");
    let owner = StandIn::join(&coordinator, "owner");
    let owner_link = owner.link(&coordinator, refuse_all());
    let builder = publishes(&coordinator, &coordinator.invite("builder"), "builder");
    assert!(matches!(builder, Own::Uploaded { .. }), "{builder:?}");
    let code = owner_link
        .call(
            "coordinator_invite_for",
            json!({"name": "lab", "provisioned_by": owner.id}),
        )
        .unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let lab = publishes(&coordinator, &code, "lab");
    let release = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("releases/r1-x86_64-linux/release.json");
    let kept: Value = serde_json::from_slice(&std::fs::read(release).unwrap()).unwrap();
    assert_eq!(kept["manifest"]["build"], "builder", "{lab:?}");
    let Own::Refused { error } = lab else {
        panic!("not refused: {lab:?}");
    };
    assert!(error.starts_with("provisioned_host"), "{error}");
}
