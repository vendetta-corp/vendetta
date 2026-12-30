//! Who a worker is once it joins (docs/dev/hosts.md): a key is public, so a
//! made host's code gives nobody another worker's place, and wrong codes
//! hold up no join.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

/// Joins with `code` under identity key `identity`: what is answered.
fn join_as(coordinator: &Coordinator, code: &str, identity: &str) -> Own {
    client::one_exchange(
        &coordinator.direct,
        Own::Join(Join {
            code: code.into(),
            name: "x".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            tags: Vec::new(),
            version: "0".into(),
            revision: None,
            build: "stand-in".into(),
            identity_pub: identity.into(),
            seal_pub: STANDARD.encode([9; 32]),
        }),
    )
    .unwrap()
}

/// A code for host `name` of `maker`'s.
fn code_for(maker: &StandIn, link: &Linked, name: &str) -> String {
    let asked = json!({"name": name, "provisioned_by": maker.id});
    let invited = link.call("coordinator_invite_for", asked).unwrap();
    invited["code"].as_str().unwrap().to_owned()
}

#[test]
fn a_made_host_joins_as_no_worker_but_itself() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "icons = \"text\"\n");
    let a_id = a.join(&coordinator, "a");
    let owned =
        (a.0).run(|| vendetta_people::identity::public(&vendetta_people::identity::key().unwrap()));
    let [maker, other] = ["maker", "other"].map(|name| StandIn::join(&coordinator, name));
    let link = maker.link(&coordinator, refuse_all());
    let link_other = other.link(&coordinator, refuse_all());
    let refused = |what: &str, answer: Own| {
        let Own::Refused { error } = answer else {
            panic!("{what}: {answer:?}");
        };
        assert!(error.contains("provisioned_host"), "{what}: {error}");
    };
    let joined = |answer: Own| match answer {
        Own::Joined(joined) => joined.worker_id,
        other => panic!("{other:?}"),
    };
    let known = |id: &str| {
        let workers = coordinator.world.workers().unwrap();
        let worker = workers.into_iter().find(|worker| worker.id == id).unwrap();
        (worker.name, format!("{:?}", worker.state))
    };

    // As one of the owner's, up and linked.
    refused(
        "a's key",
        join_as(&coordinator, &code_for(&maker, &link, "lab"), &owned),
    );
    assert_eq!(known(&a_id), ("a".into(), "Linked".into()));
    assert_eq!(a.status()["state"], "linked");

    // As a host of another maker's, or another of its own maker's.
    let lab = STANDARD.encode([5; 32]);
    let code = code_for(&maker, &link, "lab");
    let lab_id = joined(join_as(&coordinator, &code, &lab));
    refused(
        "lab for other",
        join_as(&coordinator, &code_for(&other, &link_other, "lab"), &lab),
    );
    refused(
        "lab-2 for maker",
        join_as(&coordinator, &code_for(&maker, &link, "lab-2"), &lab),
    );
    assert_eq!(known(&lab_id).0, "lab");
    let made = link.call("coordinator_provisioned", json!({})).unwrap();
    assert_eq!(made["workers"][0]["id"], lab_id.as_str(), "{made}");
    // Itself again, it keeps its id: with the code whose answer was lost, or
    // another its maker asks for it.
    let code = code_for(&maker, &link, "lab");
    for _ in 0..2 {
        assert_eq!(joined(join_as(&coordinator, &code, &lab)), lab_id);
    }

    // As one that left; reinstalled, that one is itself with the owner's own.
    coordinator.call("coordinator_remove", json!({"id": a_id}));
    refused(
        "a's key, gone",
        join_as(&coordinator, &code_for(&maker, &link, "lab-3"), &owned),
    );
    let again = join_as(&coordinator, &coordinator.invite("a"), &owned);
    assert_eq!(joined(again), a_id);
    // Enrolled still, too.
    let again = join_as(&coordinator, &coordinator.invite("a"), &owned);
    assert_eq!(joined(again), a_id);
    assert_eq!(known(&a_id).0, "a");
}

#[test]
fn wrong_codes_hold_up_no_join() {
    let coordinator = Coordinator::start("");
    let maker = StandIn::join(&coordinator, "maker");
    let link = maker.link(&coordinator, refuse_all());
    let code = code_for(&maker, &link, "lab");
    let key = STANDARD.encode([5; 32]);
    for _ in 0..20 {
        let answer = join_as(&coordinator, "WRONG", &key);
        assert!(matches!(answer, Own::Refused { .. }), "{answer:?}");
    }
    let answer = join_as(&coordinator, &code, &key);
    assert!(matches!(answer, Own::Joined(_)), "{answer:?}");
}

/// A code its worker redeemed is that worker's until it links, never one's
/// that is gone: a run is not remembered once it is.
#[test]
fn a_run_that_is_gone_does_not_come_back_with_its_code() {
    let coordinator = Coordinator::start("");
    let maker = StandIn::join(&coordinator, "maker");
    let link = maker.link(&coordinator, refuse_all());
    let key = STANDARD.encode([5; 32]);
    let run = |name: &str| {
        let kind =
            json!({"kind": "svc", "name": "Service run", "glyph": "S", "svg": "", "png": ""});
        let asked = json!({"name": name, "provisioned_by": maker.id, "run": kind});
        let invited = link.call("coordinator_invite_for", asked).unwrap();
        let code = invited["code"].as_str().unwrap().to_owned();
        let Own::Joined(joined) = join_as(&coordinator, &code, &key) else {
            panic!("{name} did not join");
        };
        let (dir, instance) = crate::world::worker::folders(name);
        let run = StandIn {
            id: joined.worker_id,
            token: joined.token,
            name: name.into(),
            instance,
            channels: Default::default(),
            _dir: dir,
        };
        (code, run)
    };
    let over = |what: &str, code: &str| {
        let answer = join_as(&coordinator, code, &key);
        let Own::Refused { error } = answer else {
            panic!("{what}: {answer:?}");
        };
        assert!(error.contains("used already"), "{what}: {error}");
        let made = link.call("coordinator_provisioned", json!({})).unwrap();
        assert_eq!(made["workers"], json!([]), "{what}");
    };
    let leave = |run: &StandIn| {
        let (worker_id, token) = (run.id.clone(), run.token.clone());
        let left = client::one_exchange(&coordinator.direct, Own::Leave { worker_id, token });
        assert!(matches!(left, Ok(Own::Left)), "{left:?}");
    };

    let (code, linked) = run("svc-linked");
    drop(linked.link(&coordinator, refuse_all()));
    leave(&linked);
    over("linked, then left", &code);
    let (code, unlinked) = run("svc-unlinked");
    leave(&unlinked);
    over("left before it linked", &code);
    let (code, removed) = run("svc-removed");
    drop(removed.link(&coordinator, refuse_all()));
    coordinator.call("coordinator_remove", json!({"id": removed.id}));
    over("removed by the owner", &code);
}
