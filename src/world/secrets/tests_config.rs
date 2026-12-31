//! Secrets tests for config secret references, provider claims, and policy confirmation.

use super::super::*;
use super::{Asker, Vault};

/// ntfy sending the value, the owner's alert, a restart, and webhooks
/// starting with the provider down): a reference waits for the owner's
/// confirmation of the config they were shown; a plugin reads only what its
/// own table names; a changed reference, path, or command waits again; a new
/// provider waits before it is asked anything; `[secrets]` loosening waits
/// and tightening applies at once; a provider not up is waited for; locked
/// and signed out say so; reads are audited as the plugin's.
#[test]
fn config_references_read_once_the_owner_confirms_them() {
    const BANK: &str = "test://Personal/Bank";
    const TELEGRAM: &str = "test://Personal/Telegram bot";
    const NTFY: &str = "test://Personal/ntfy";
    let world = World::new();
    let mut vault = Some(Vault::serve());
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "config-agent");
    let reader = |command: &[&str], token: &str, hooks: Option<&str>| {
        let mut table = format!(
            "\n[plugins.reader]\ncommand = {}\ntoken = {{ secret = \"{token}\" }}\n",
            json!(command)
        );
        if let Some(hooks) = hooks {
            table.push_str(&format!(
                "hooks = {{ deploy = {{ secret = {{ secret = \"{hooks}\" }} }} }}\n"
            ));
        }
        table
    };
    let ntfy = format!("\n[plugins.ntfy]\nenabled = false\ntoken = {{ secret = \"{NTFY}\" }}\n");
    let command = ["/bin/sh", "reader"];
    let config = |reference: &str| {
        world.secret_as(
            Asker::Plugin("reader", false),
            "secret_config",
            json!({"reference": reference}),
        )
    };
    let reads = |vault: &Option<Vault>, reference: &str| {
        let read = config(reference).unwrap();
        assert!(
            read["value"] == vault.as_ref().unwrap().value(reference).as_str(),
            "another value"
        );
    };
    let refused = |result: anyhow::Result<Value>| format!("{:#}", result.expect_err("refused"));
    let owner = |method: &str, params: Value| world.secret(None, method, params).unwrap();
    let confirm = || {
        let pending = world.config_pending();
        assert!(
            pending["hash"].is_string(),
            "nothing waits for confirmation"
        );
        owner("secret_policy_confirm", json!({"hash": pending["hash"]}));
        assert!(
            world.config_pending().is_null(),
            "confirming left it pending"
        );
    };
    let new_refs = |pending: &Value| -> Vec<(String, String)> {
        pending["references"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|reference| reference["new"] == true)
            .map(|reference| {
                (
                    reference["plugin"].as_str().unwrap().into(),
                    reference["reference"].as_str().unwrap().into(),
                )
            })
            .collect()
    };

    // A config reference waits for the owner to confirm it.
    world.configure(&format!("{ntfy}{}", reader(&command, BANK, None)));
    assert!(refused(config(BANK)).starts_with("secrets_pending"));
    let pending = world.config_pending();
    let named: Vec<(String, Vec<Value>, String, bool)> = pending["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reference| {
            (
                reference["plugin"].as_str().unwrap().into(),
                reference["path"].as_array().unwrap().clone(),
                reference["reference"].as_str().unwrap().into(),
                reference["new"] == true,
            )
        })
        .collect();
    assert!(
        named.contains(&("reader".into(), vec![json!("token")], BANK.into(), true)),
        "{named:?}"
    );
    assert!(
        named.contains(&("ntfy".into(), vec![json!("token")], NTFY.into(), true)),
        "{named:?}"
    );
    assert!(
        vault.as_ref().unwrap().calls("reveal").is_empty(),
        "a value was read before confirmation"
    );

    // Only the owner confirms, and only the config they were shown.
    let hash = pending["hash"].clone();
    world
        .secret_as(
            Asker::Script,
            "secret_policy_confirm",
            json!({"hash": hash}),
        )
        .expect_err("a script confirmed");
    world
        .secret(Some(&agent), "secret_policy_confirm", json!({"hash": hash}))
        .expect_err("an agent confirmed");
    world
        .secret_as(
            Asker::Plugin("reader", false),
            "secret_policy_confirm",
            json!({"hash": hash}),
        )
        .expect_err("a plugin confirmed");
    let stale = refused(world.secret(
        None,
        "secret_policy_confirm",
        json!({"hash": format!("stale{}", hash.as_str().unwrap())}),
    ));
    assert!(stale.contains("changed"), "{stale}");
    assert_eq!(world.config_pending()["hash"], hash);
    assert!(refused(config(BANK)).starts_with("secrets_pending"));

    // Once confirmed, the plugin reads the value, as the worker.
    confirm();
    reads(&vault, BANK);
    let reveals = vault.as_ref().unwrap().calls("reveal");
    assert!(
        !reveals.is_empty()
            && reveals
                .iter()
                .all(|call| call["caller"]["kind"] == "worker"),
        "{reveals:?}"
    );

    // A plugin reads only what its own table names; nobody else calls secret_config.
    for reference in [NTFY, TELEGRAM, "test://Agents/GitHub PAT"] {
        config(reference).expect_err(reference);
    }
    world
        .secret(Some(&agent), "secret_config", json!({"reference": BANK}))
        .expect_err("an agent");
    world
        .secret(None, "secret_config", json!({"reference": BANK}))
        .expect_err("the owner");
    world
        .secret_as(Asker::Script, "secret_config", json!({"reference": BANK}))
        .expect_err("a script");

    // Pointing a plugin at another item waits for confirmation again.
    world.configure(&format!("{ntfy}{}", reader(&command, TELEGRAM, None)));
    assert!(refused(config(TELEGRAM)).starts_with("secrets_pending"));
    assert_eq!(
        new_refs(&world.config_pending()),
        [("reader".into(), TELEGRAM.into())]
    );
    config(BANK).expect_err("a reference no longer named still reads");
    confirm();
    reads(&vault, TELEGRAM);

    // A reference deeper in a table is confirmed at its path.
    world.configure(&format!("{ntfy}{}", reader(&command, TELEGRAM, Some(BANK))));
    let paths: Vec<Value> = world.config_pending()["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|reference| reference["new"] == true)
        .map(|reference| reference["path"].clone())
        .collect();
    assert_eq!(paths, [json!(["hooks", "deploy", "secret"])]);
    confirm();
    reads(&vault, BANK);

    // A reference is confirmed with its plugin's command: a changed command waits again.
    world.configure(&format!(
        "{ntfy}{}",
        reader(&["/bin/sh", "reader", "--moved"], TELEGRAM, Some(BANK))
    ));
    let pending = world.config_pending();
    let mut changed: Vec<String> = new_refs(&pending)
        .into_iter()
        .map(|(_, reference)| reference)
        .collect();
    changed.sort();
    assert_eq!(changed, [BANK, TELEGRAM]);
    assert!(
        pending["references"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|reference| reference["plugin"] == "reader")
            .all(|reference| reference["command"].is_array()),
        "{pending}"
    );
    assert!(refused(config(TELEGRAM)).starts_with("secrets_pending"));
    confirm();
    reads(&vault, TELEGRAM);
    let settled = format!("{ntfy}{}", reader(&command, TELEGRAM, Some(BANK)));
    world.configure(&settled);
    if !world.config_pending().is_null() {
        confirm();
    }
    reads(&vault, TELEGRAM);

    // A provider other than the shipped one waits for the owner before it is asked anything.
    world.configure(&format!(
        "{settled}\n[plugins.extra-secrets]\ncommand = [\"/bin/true\"]\n"
    ));
    let extra = Vault::serve_as("extra", "extra-secrets");
    let mut pending = Value::Null;
    wait("the new provider waits for the owner", || {
        pending = world.config_pending();
        !pending["providers"].is_null()
    });
    let claims: Vec<(Value, Value)> = pending["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|claim| (claim["scheme"].clone(), claim["plugin"].clone()))
        .collect();
    assert_eq!(claims, [(json!("extra"), json!("extra-secrets"))]);
    let searched = world.secret(
        None,
        "secret_search",
        json!({"query": "github", "scheme": "extra"}),
    );
    assert!(
        searched
            .as_ref()
            .map_or(true, |answer| answer["items"] == json!([])),
        "{searched:?}"
    );
    let unconfirmed = refused(world.secret(
        None,
        "secret_reveal",
        json!({"references": ["extra://Agents/GitHub PAT"], "any_vault": true}),
    ));
    assert!(
        unconfirmed.starts_with("secrets_unavailable") && unconfirmed.contains("confirm"),
        "{unconfirmed}"
    );
    assert!(
        extra.calls("").is_empty(),
        "an unconfirmed provider was asked"
    );
    confirm();
    let found = owner(
        "secret_search",
        json!({"query": "github", "scheme": "extra"}),
    );
    assert_eq!(
        found["items"][0]["reference"], "extra://Agents/GitHub PAT",
        "{found}"
    );
    drop(extra);
    world.configure(&settled);

    // Config's [secrets] loosening waits for confirmation and tightening applies at once.
    world.configure(&format!(
        "{settled}\n[secrets]\nyolo = true\nagent_vaults = [\"test://Agents\"]\n"
    ));
    let view = owner("secret_policy", json!({}));
    assert_eq!(view["config_pending"]["policy"]["yolo"], true, "{view}");
    assert_eq!(view["effective"]["yolo"], false, "{view}");
    assert!(
        view["effective"]["agent_vaults"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{view}"
    );
    assert_eq!(
        world
            .secret(Some(&agent), "secret_status", json!({}))
            .unwrap()["yolo"],
        false
    );
    let found = |agent| {
        world
            .secret(Some(agent), "secret_search", json!({"query": "github"}))
            .unwrap()["items"]
            .clone()
    };
    assert_eq!(found(&agent), json!([]));
    confirm();
    let view = owner("secret_policy", json!({}));
    assert!(
        view["effective"]["yolo"] == true
            && view["effective"]["agent_vaults"] == json!(["test://Agents"]),
        "{view}"
    );
    assert_eq!(found(&agent)[0]["reference"], "test://Agents/GitHub PAT");
    world.configure(&format!(
        "{settled}\n[secrets]\nagent_vaults = [\"test://Agents\"]\n"
    ));
    let view = owner("secret_policy", json!({}));
    assert!(
        view["effective"]["yolo"] == false && view["config_pending"].is_null(),
        "{view}"
    );
    assert_eq!(owner("secret_status", json!({}))["yolo"], false);

    // Removing an allow entry's projects or field, or widening to every vault, loosens;
    // a mixed change tightens at once.
    let npm = "test://Agents/npm/token";
    let secrets_table = |agent_vaults: &[&str], allow: &[(&str, Option<&[&str]>)]| {
        let mut lines = format!("\n[secrets]\nagent_vaults = {}\n", json!(agent_vaults));
        for (item, projects) in allow {
            lines.push_str(&format!("[[secrets.allow]]\nitem = {}\n", json!(item)));
            if let Some(projects) = projects {
                lines.push_str(&format!("projects = {}\n", json!(projects)));
            }
        }
        lines
    };
    let allowed = |policy: &Value| -> Vec<(String, Vec<Value>)> {
        let mut found: Vec<(String, Vec<Value>)> = policy["allow"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                (
                    entry["item"].as_str().unwrap().into(),
                    entry["projects"].as_array().cloned().unwrap_or_default(),
                )
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    let alpha: &[&str] = &["alpha"];
    let start = secrets_table(&["test://Agents"], &[(npm, Some(alpha))]);
    for (label, table) in [
        (
            "an allow entry for every project",
            secrets_table(&["test://Agents"], &[(npm, None)]),
        ),
        (
            "an allow entry for every field",
            secrets_table(&["test://Agents"], &[("test://Agents/npm", Some(alpha))]),
        ),
        (
            "every vault",
            secrets_table(&["test://*"], &[(npm, Some(alpha))]),
        ),
    ] {
        world.configure(&format!("{settled}{start}"));
        if !world.config_pending().is_null() {
            confirm();
        }
        world.configure(&format!("{settled}{table}"));
        assert!(
            !world.config_pending().is_null(),
            "{label} did not wait for confirmation"
        );
        let effective = owner("secret_policy", json!({}))["effective"].clone();
        assert_eq!(
            effective["agent_vaults"],
            json!(["test://Agents"]),
            "{label}: {effective}"
        );
        assert_eq!(
            allowed(&effective),
            [(npm.to_owned(), vec![json!("alpha")])],
            "{label}"
        );
    }
    world.configure(&format!("{settled}{start}"));
    if !world.config_pending().is_null() {
        confirm();
    }
    world.configure(&format!(
        "{settled}{}",
        secrets_table(&["test://Agents", "test://Personal"], &[])
    ));
    assert!(
        !world.config_pending().is_null(),
        "a new vault did not wait"
    );
    let effective = owner("secret_policy", json!({}))["effective"].clone();
    assert!(
        effective["agent_vaults"] == json!(["test://Agents"]) && allowed(&effective).is_empty(),
        "{effective}"
    );
    confirm();
    world.configure(&format!(
        "{settled}{}",
        secrets_table(&["test://Agents"], &[])
    ));

    // A provider not up yet is waited for, then secrets_unavailable.
    drop(vault.take());
    let started = std::time::Instant::now();
    let gone = refused(world.secret_as(
        Asker::Plugin("reader", false),
        "secret_config",
        json!({"reference": BANK, "wait_ms": 300}),
    ));
    assert!(gone.starts_with("secrets_unavailable"), "{gone}");
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(250),
        "it did not wait: {took:?}"
    );
    let back = vendetta_instance::spawn(|| {
        // sleep-ok: the provider comes back while the call below already waits for it.
        std::thread::sleep(std::time::Duration::from_millis(300));
        Vault::serve()
    });
    let read = world
        .secret_as(
            Asker::Plugin("reader", false),
            "secret_config",
            json!({"reference": BANK, "wait_ms": 10000}),
        )
        .unwrap();
    vault = Some(back.join().unwrap());
    assert!(
        read["value"] == vault.as_ref().unwrap().value(BANK).as_str(),
        "another value"
    );

    // A locked or signed-out provider says so.
    for (state, code) in [
        ("locked", "secrets_locked"),
        ("signed_out", "secrets_signed_out"),
    ] {
        vault.as_ref().unwrap().set_state(state);
        assert!(refused(config(BANK)).starts_with(code), "{state}");
    }
    vault.as_ref().unwrap().set_state("ready");
    reads(&vault, BANK);

    // Config reads are audited as the plugin's, and no value is kept anywhere.
    let entries = owner("secret_audit", json!({"limit": 1000}))["entries"]
        .as_array()
        .unwrap()
        .clone();
    let plugin_reads: Vec<&Value> = entries
        .iter()
        .filter(|entry| {
            entry["action"] == "reveal"
                && entry["actor"]["kind"] == "plugin"
                && entry["actor"]["name"] == "reader"
        })
        .collect();
    assert!(!plugin_reads.is_empty());
    assert!(
        plugin_reads
            .iter()
            .any(|entry| entry["actor"]["path"] == json!(["hooks", "deploy", "secret"]))
    );
    assert!(
        plugin_reads
            .iter()
            .filter(|entry| entry["outcome"] == "ok")
            .all(|entry| entry["granted"] == json!({"by": "config"}))
    );
    assert!(
        entries.iter().any(|entry| entry["action"] == "policy"),
        "confirmation is not audited"
    );
    assert_eq!(
        world.leaks(vault.as_ref().unwrap(), &[]),
        Vec::<(PathBuf, String)>::new()
    );
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(vendetta_protocol_rt::state_directory().join("secrets")).unwrap()
    {
        let path = entry.unwrap().path();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{path:?} is not private");
    }
}
