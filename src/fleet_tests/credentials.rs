//! Credentials synced through a coordinator, sealed end to end (once
//! `tests/coordinator_credentials.py`): a synced credential reaches every
//! enrolled worker and never the coordinator's state in plain; a worker
//! joined later gets it once the owner gives it from a holder's Secrets
//! page; a removed worker is left out of the next version; and a push under
//! a stale refresh epoch is refused.

use super::*;
use base64::Engine;

#[test]
fn a_synced_credential_reaches_each_worker_sealed_and_the_coordinator_never_reads_it() {
    timers(&[("COORDINATOR_POLL", "100")]);
    // Fixture values only, unique to this run.
    let nonce = std::process::id() as u128 * 1_000_003 + Instant::now().elapsed().as_nanos();
    let value = format!("fixture-credential-{nonce:x}-Kq7Wz2");
    let changed = format!("fixture-credential-changed-{nonce:x}-Pm4Ty8");
    let coordinator = Coordinator::start("");
    let start = |name: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        let id = worker.join(&coordinator, name);
        (worker, id)
    };
    let ((a, a_id), (b, b_id)) = thread::scope(|scope| {
        let b = scope.spawn(|| start("b"));
        (start("a"), b.join().unwrap())
    });
    let kept = |worker: &Worker| -> Option<Value> {
        let path = worker.state().join("coordinator/credentials/fixture.json");
        std::fs::read(path)
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    };
    let keys = |record: &Value| -> std::collections::BTreeSet<String> {
        record["keys"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    let encoded = |text: &str| base64::engine::general_purpose::STANDARD.encode(text);
    let stored_path = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("credentials/fixture.json");
    let holds = |text: &str| -> Vec<PathBuf> {
        let needles = [text.as_bytes().to_vec(), encoded(text).into_bytes()];
        let mut found = Vec::new();
        let mut stack = vec![coordinator.world.dir.path().to_owned()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(
                    std::fs::read_dir(&path)
                        .unwrap()
                        .flatten()
                        .map(|entry| entry.path()),
                );
            } else if let Ok(data) = std::fs::read(&path)
                && needles
                    .iter()
                    .any(|needle| data.windows(needle.len()).any(|w| w == needle.as_slice()))
            {
                found.push(path);
            }
        }
        found
    };

    // Unsynced by default; added, it reaches A and B, sealed to each.
    assert_eq!(
        a.owner("credential_list", json!({})),
        json!({"credentials": []})
    );
    a.owner(
        "credential_sync",
        json!({"name": "fixture", "value": encoded(&value)}),
    );
    for worker in [&a, &b] {
        let record = wait(
            || "a worker did not get the credential".into(),
            || kept(worker),
        );
        assert_eq!(record["version"], 1, "{record}");
        assert_eq!(
            keys(&record),
            [a_id.clone(), b_id.clone()].into(),
            "{record}"
        );
    }

    // B reads it through its synced provider, as its agents and sandboxes do.
    let found = b
        .try_owner(
            "secret_search",
            json!({"query": "fixture", "scheme": "synced"}),
        )
        .unwrap();
    assert!(
        !found.to_string().contains(&value),
        "a search showed the value"
    );
    let references: Vec<&Value> = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["reference"])
        .collect();
    assert_eq!(references, [&json!("synced://synced/fixture")]);
    let read = b
        .try_owner(
            "secret_reveal",
            json!({"references": ["synced://synced/fixture"], "any_vault": true}),
        )
        .unwrap();
    assert!(
        read["values"][0]["value"] == value.as_str(),
        "B read another value"
    );

    // The coordinator's state holds no plaintext.
    assert_eq!(holds(&value), Vec::<PathBuf>::new());
    assert!(stored_path.exists());

    // A worker joined later waits for the owner, who gives it from a holder's Secrets page.
    let (c, c_id) = start("c");
    let pending = a.owner("credential_list", json!({}))["credentials"][0].clone();
    assert_eq!(pending["pending"], json!([c_id]), "{pending}");
    assert!(kept(&c).is_none());
    let row = wait(
        || "A's Secrets page does not offer C the credential".into(),
        || {
            let page = a
                .try_owner("ui_page", json!({"plugin": "vendetta", "page": "secrets"}))
                .ok()?;
            let row = page["nodes"]["synced:fixture"].clone();
            row["actions"]
                .as_array()?
                .iter()
                .any(|action| action["label"] == "Give to c")
                .then_some(row)
        },
    );
    assert_eq!(row["detail"], "Version 1 · on 2 workers", "{row}");
    let given = a.owner(
        "ui_call",
        json!({"plugin": "vendetta", "page": "secrets", "node": "synced:fixture", "item": 0, "choice": 0}),
    );
    assert!(given.to_string().contains("Gave"), "{given}");
    let record = wait(
        || "C did not get the credential once given".into(),
        || kept(&c),
    );
    assert!(
        record["version"] == 2 && keys(&record).contains(&c_id),
        "{record}"
    );
    let refused = b
        .try_owner(
            "credential_approve",
            json!({"name": "fixture", "worker": "c"}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").contains("already"), "{refused:#}");

    // Removed, B is left out of the next version.
    coordinator.call("coordinator_remove", json!({"id": b_id}));
    a.owner(
        "credential_sync",
        json!({"name": "fixture", "value": encoded(&changed)}),
    );
    let record = wait(
        || "C did not get version 3".into(),
        || kept(&c).filter(|record| record["version"] == 3),
    );
    assert_eq!(
        keys(&record),
        [a_id.clone(), c_id.clone()].into(),
        "{record}"
    );
    let stored: Value = serde_json::from_slice(&std::fs::read(&stored_path).unwrap()).unwrap();
    assert!(
        stored["version"] == 3 && stored["keys"].get(&b_id).is_none(),
        "{stored}"
    );
    assert_eq!(holds(&changed), Vec::<PathBuf>::new());

    // A refresh push-back under a stale epoch is refused, and changes nothing.
    let link = StandIn::of(&a, "a-again").link(&coordinator, refuse_all());
    let mut stale = stored.clone();
    stale["version"] = json!(4);
    let refused = link
        .call(
            "credential_put",
            json!({"credential": stale, "lease": {"job": "refresh:fixture", "epoch": 7}}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("lease_stale"),
        "{refused:#}"
    );
    drop(link);
    let after: Value = serde_json::from_slice(&std::fs::read(&stored_path).unwrap()).unwrap();
    assert_eq!(after, stored, "a refused push changed the record");
}
