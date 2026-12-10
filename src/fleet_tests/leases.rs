//! Leases end to end (docs/dev/coordinator.md): this process's worker runs
//! two scripted plugins under a lease, one held (`chat`) and one strict
//! (`personal-hub`); a stand-in worker on its own link asks for them too.

use super::*;

const TTL_MS: u64 = 1000;
const CHAT: &str = "chat:chatty:me";
const HUB: &str = "personal-hub";

fn plugin(pids: &std::path::Path, name: &str, lease: &str, extra: &str) -> String {
    let pids = pids.join(format!("{name}.pids"));
    let script = format!("echo $$ >> {}; exec cat >/dev/null", pids.display());
    format!(
        "[plugins.{name}]\ncommand = [\"/bin/sh\", \"-c\", {}]\nlease = \"{lease}\"\n{extra}",
        toml::Value::String(script)
    )
}

fn pid(pids: &std::path::Path, name: &str) -> Option<i32> {
    running(&pids.join(format!("{name}.pids")))
}

#[test]
fn a_leased_plugin_runs_on_its_holder_alone_and_a_strict_one_stops_with_the_coordinator() {
    timers(&[
        ("LEASE_TTL", &TTL_MS.to_string()),
        ("COORDINATOR_POLL", "100"),
    ]);
    let ttl = Duration::from_millis(TTL_MS);
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    let worker = Worker::start(
        "a",
        &format!(
            "icons = \"text\"\n{}{}",
            plugin(pids.path(), "chatty", "chat", "owner_id = \"me\"\n"),
            plugin(pids.path(), "hubby", "personal-hub", "")
        ),
    );
    let pid = |name: &str| pid(pids.path(), name);
    // No [coordinator] table yet: the lease key is ignored and it runs both.
    let alone = [
        wait(|| "chatty did not start alone".into(), || pid("chatty")),
        wait(|| "hubby did not start alone".into(), || pid("hubby")),
    ];

    // Joined, it stops what it ran alone before it asks for a lease, then
    // holds both: the only worker linked.
    let id = worker.join(&coordinator, "a");
    wait(
        || "A plugin run alone outlived the join".into(),
        || (!alone.iter().any(|pid| alive(*pid))).then_some(()),
    );
    let chatty = wait(|| "chatty did not start leased".into(), || pid("chatty"));
    wait(|| "hubby did not start leased".into(), || pid("hubby"));
    let listed = coordinator.call("list_workers", json!({}));
    let jobs: Vec<(String, String)> = listed["workers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|worker| {
            worker["leases"].as_array().unwrap().iter().map(|lease| {
                (
                    lease["job"].as_str().unwrap().to_owned(),
                    worker["id"].as_str().unwrap().to_owned(),
                )
            })
        })
        .collect();
    assert!(jobs.contains(&(CHAT.into(), id.clone())), "{listed}");
    assert!(jobs.contains(&(HUB.into(), id.clone())), "{listed}");
    let status = wait(
        || "The worker did not say it holds both".into(),
        || {
            let status = worker.status();
            (status["leases"].as_array().map(Vec::len) == Some(2)).then_some(status)
        },
    );
    let held = status["leases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lease| lease["job"] == CHAT)
        .unwrap()
        .clone();
    assert_eq!(held["holder"], id.as_str(), "{status}");

    // A stale epoch is refused, and so is a write guarded by one: as
    // another enrolled worker on its own link.
    let other = StandIn::join(&coordinator, "x");
    let linked = other.link(&coordinator, refuse_all());
    let epoch = held["epoch"].as_u64().unwrap();
    for (method, params) in [
        ("lease_renew", json!({"job": CHAT, "epoch": epoch})),
        ("lease_renew", json!({"job": CHAT, "epoch": epoch - 1})),
        (
            "lease_release",
            json!({"job": CHAT, "epoch": epoch, "lease": {"job": CHAT, "epoch": epoch}}),
        ),
    ] {
        let error = linked.call(method, params).unwrap_err();
        assert!(
            format!("{error:#}").contains("lease_stale"),
            "{method}: {error:#}"
        );
    }
    let answer = linked.call("lease_acquire", json!({"job": CHAT})).unwrap();
    assert_eq!(answer["holder"], id.as_str(), "{answer}");
    assert_eq!(
        pid("chatty"),
        Some(chatty),
        "A refused write changed something"
    );

    // The coordinator unreachable: the strict job stops at its grant's
    // expiry, the held one runs on, and the job moves to the other a TTL
    // after the holder's link ended.
    coordinator.cut();
    let cut = Instant::now();
    wait_for(
        3 * ttl,
        || "The strict job ran past its expiry".into(),
        &mut || pid("hubby").is_none().then_some(()),
    );
    assert!(cut.elapsed() <= 2 * ttl, "{:?}", cut.elapsed());
    let until = Instant::now() + ttl / 2;
    while Instant::now() < until {
        assert_eq!(pid("chatty"), Some(chatty), "The held job stopped");
        thread::sleep(Duration::from_millis(50));
    }
    let status = worker.status();
    assert!(
        status["state"] == "unreachable" || status["state"] == "linking",
        "{status}"
    );
    let leases: Vec<&str> = status["leases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lease| lease["job"].as_str().unwrap())
        .collect();
    assert_eq!(leases, [CHAT], "{status}");
    let moved = wait(
        || "The job did not move to the other worker".into(),
        || {
            let answer = linked.call("lease_acquire", json!({"job": CHAT})).ok()?;
            (answer["holder"] == other.id.as_str()).then_some(answer)
        },
    );
    assert!(
        cut.elapsed() >= ttl * 9 / 10,
        "moved after {:?}",
        cut.elapsed()
    );
    assert!(moved["epoch"].as_u64().unwrap() > epoch, "{moved}");
}
