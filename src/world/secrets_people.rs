//! Passwords the admin shares with people (once `tests/secrets_people.py`):
//! the admin's worker with the stand-in password manager, ana a person whose
//! worker runs and lists her sandbox project pinebox, bea a person in the
//! registry only. With `sharing_set`, ana gets the Agents vault and the Team
//! wiki item of Shared, and pinebox the Bank item of Personal; bea nothing.
//! On the admin's link sockets, as each person's worker calls, then from
//! ana's own worker.

use super::people::{Linked, person, registry};
use super::secrets::{MARKER, Vault};
use super::worker::Worker;
use super::*;

/// An agent's key on ana's worker, as her worker names it.
const THEIR_KEY: &str = "vendetta:conversation:v1/6:claude/3:s-1";
const SAVED: &str = "vt-fixture-saved-Ns3Pq8Wd1Lk6";

#[test]
fn the_admin_shares_vaults_and_items_and_each_person_reaches_only_theirs() {
    let (dir, instance) = super::worker::folders("admin");
    let state = instance.run(vendetta_protocol_rt::state_directory);
    registry(&state, &[("ana", "Ana"), ("bea", "Bea")]);
    let path = dir.path().to_path_buf();
    let admin = Worker::start_in(
        instance,
        &path,
        Some(dir),
        "[people]\nmaster = false\n",
        None,
    )
    .unwrap();
    let vault = Vault::serve_in(&admin);
    let owner = admin.owner();
    let call = |method: &str, params: Value| admin.as_agent(&owner, method, params);
    // The owner trusts the stand-in, as any provider but the shipped one needs.
    let mut pending = Value::Null;
    wait("the stand-in waits for confirmation", || {
        pending = call("secret_policy", json!({})).unwrap()["config_pending"].clone();
        !pending.is_null()
    });
    call("secret_policy_confirm", json!({"hash": pending["hash"]})).unwrap();

    // Ana's worker lists pinebox, as `vendetta sandbox project add` would; no container runs.
    let pinebox = path.join("pinebox");
    std::fs::create_dir_all(&pinebox).unwrap();
    let ana = person(&admin, "ana", |instance, _| {
        let sandboxes = instance
            .run(vendetta_protocol_rt::state_directory)
            .join("sandboxes");
        private(&sandboxes);
        std::fs::write(
            sandboxes.join("projects.json"),
            json!({"pinebox": {"repo": pinebox, "origin": "existing", "created_ms": 0}})
                .to_string(),
        )
        .unwrap();
        std::fs::set_permissions(
            sandboxes.join("projects.json"),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        String::new()
    });

    let share = |to: &str, what: &str, on: bool| {
        call("sharing_set", json!({"to": to, "what": what, "on": on}))
    };
    share("person:ana", "vault:test://Agents", true).unwrap();
    share("person:ana", "item:test://Shared/Team wiki", true).unwrap();
    // The admin's link reads pinebox from her worker's `projects`.
    wait("the admin's link lists ana's pinebox", || {
        share("project:ana/pinebox", "item:test://Personal/Bank", true).map_or_else(
            |error| !format!("{error:#}").starts_with("sharing_unknown"),
            |_| true,
        )
    });
    let store: Value =
        serde_json::from_slice(&std::fs::read(state.join("sharing.json")).unwrap()).unwrap();
    for entry in [
        json!({"to": "person:ana", "what": "vault:test://v-agents"}),
        json!({"to": "person:ana", "what": "item:test://v-shared/i-wiki"}),
        json!({"to": "project:ana/pinebox", "what": "item:test://v-personal/i-bank"}),
    ] {
        assert!(
            store["entries"].as_array().unwrap().contains(&entry),
            "{store}"
        );
    }

    // On the admin's link socket, as ana's worker calls: the vaults she gets
    // some of, no account, writable only where given whole; pinebox adds its own.
    let mut link = Linked::to_admin(&admin, "ana", "ana");
    let mut ana_call = |method: &str, params: Value| link.call(method, params);
    let status = ana_call("admin_secret_status", json!({})).unwrap();
    let providers = status["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 1, "{status}");
    assert_eq!(providers[0]["scheme"], "test", "{status}");
    let seen = &providers[0]["status"];
    assert!(seen.get("account").is_none(), "{seen}");
    assert_eq!(
        (&seen["name"], &seen["state"]),
        (&json!("Fixture Vault"), &json!("ready"))
    );
    assert_eq!(
        seen["vaults"],
        json!([{"id": "v-agents", "name": "Agents", "writable": true},
               {"id": "v-shared", "name": "Shared", "writable": false}])
    );
    let ids = |status: &Value| -> Vec<String> {
        status["providers"][0]["status"]["vaults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|vault| vault["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let in_pinebox = ana_call("admin_secret_status", json!({"project": "pinebox"})).unwrap();
    assert_eq!(ids(&in_pinebox), ["v-agents", "v-personal", "v-shared"]);
    let bad = ana_call("admin_secret_status", json!({"project": "../x"})).unwrap_err();
    assert!(bad.starts_with("secrets_denied"), "{bad}");

    // Searches reach only what she gets, an item's vault only that item.
    let mut search = |query: &str, vaults: Option<&[&str]>, project: Option<&str>| {
        let mut args = json!({"scheme": "test", "query": query, "limit": 50});
        if let Some(vaults) = vaults {
            args["vaults"] = json!(vaults);
        }
        if let Some(project) = project {
            args["project"] = json!(project);
        }
        let found = ana_call("admin_secret_search", args).unwrap();
        found["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(search("github", None, None), ["GitHub PAT"]);
    assert!(search("bank", None, None).is_empty());
    assert!(search("", Some(&["v-personal"]), None).is_empty());
    let all = search("", None, None);
    assert!(
        all.iter().any(|title| title == "GitHub PAT")
            && all.iter().any(|title| title == "Team wiki")
            && !all.iter().any(|title| title == "Bank"),
        "{all:?}"
    );
    assert_eq!(search("", Some(&["v-personal"]), Some("pinebox")), ["Bank"]);

    // A reference outside her vaults is not found, by name or id, and its vault never asked.
    let mut describe = |reference: &str, project: Option<&str>| {
        let mut args = json!({"scheme": "test", "reference": reference});
        if let Some(project) = project {
            args["project"] = json!(project);
        }
        ana_call("admin_secret_describe", args)
    };
    let described = describe("test://Agents/GitHub PAT", None).unwrap();
    assert_eq!(
        (&described["item"]["id"], &described["field"]),
        (&json!("i-github"), &json!("password"))
    );
    for other in [
        "test://Personal/Bank",
        "test://v-personal/i-bank",
        "test://Twin/Token",
    ] {
        let refused = describe(other, None).unwrap_err();
        assert!(
            refused.starts_with("secrets_not_found"),
            "{other}: {refused}"
        );
    }
    assert_eq!(
        describe("test://Shared/Team wiki", None).unwrap()["item"]["id"],
        "i-wiki"
    );
    let sibling = describe("test://Personal/Telegram bot", Some("pinebox")).unwrap_err();
    assert!(
        sibling.starts_with("secrets_not_found"),
        "an item's vault gave another of its items: {sibling}"
    );

    // She reveals only what she gets, pinebox's item only there; the provider is told whose call.
    let reveal = |link: &mut Linked, vault: &str, item: &str, project: Option<&str>| {
        let mut args = json!({
            "scheme": "test", "vault": vault, "item": item, "field": "password",
            "reason": "publish v1.2",
            "context": {"actor": {"kind": "agent", "conversation_key": THEIR_KEY, "title": "Release",
                                  "project": "shop", "person": "admin"},
                        "granted": {"by": "grant", "grant": "g1"}, "program": "/usr/bin/gh"}});
        if let Some(project) = project {
            args["project"] = json!(project);
        }
        link.call("admin_secret_reveal", args)
    };
    let github = vault.value("test://Agents/GitHub PAT");
    assert!(
        reveal(&mut link, "v-agents", "i-github", None).unwrap()["value"] == github.as_str(),
        "the revealed value is not the item's"
    );
    let refused = reveal(&mut link, "v-personal", "i-bank", None).unwrap_err();
    assert!(refused.starts_with("secrets_not_found"), "{refused}");
    let told = |from: usize| -> Vec<Value> {
        vault.calls("reveal")[from..]
            .iter()
            .map(|call| call["args"]["reason"].clone())
            .collect()
    };
    assert_eq!(told(0), [json!("Shared with ana: publish v1.2")]);
    assert!(
        reveal(&mut link, "v-personal", "i-bank", Some("pinebox")).unwrap()["value"]
            == vault.value("test://Personal/Bank").as_str(),
        "not the item's value"
    );

    // She saves only into a vault given whole.
    let save = |link: &mut Linked, vault: &str, title: &str| {
        link.call(
            "admin_secret_save",
            json!({"scheme": "test", "vault": vault, "title": title, "reason": "minted",
                   "fields": {"password": SAVED}}),
        )
    };
    let read_only = save(&mut link, "v-shared", "Wiki token").unwrap_err();
    assert!(read_only.starts_with("secrets_read_only"), "{read_only}");
    let not_hers = save(&mut link, "v-personal", "Mine").unwrap_err();
    assert!(not_hers.starts_with("secrets_not_found"), "{not_hers}");
    let saved = save(&mut link, "v-agents", "CI token").unwrap();
    assert_eq!(
        (&saved["item"]["vault"]["id"], &saved["item"]["title"]),
        (&json!("v-agents"), &json!("CI token"))
    );
    let into: Vec<Value> = vault
        .calls("save")
        .iter()
        .map(|call| call["args"]["vault"].clone())
        .collect();
    assert_eq!(into, [json!("v-agents")]);

    // Bea, sharing nothing, gets nothing, nor does a hello naming ana on her socket.
    let mut bea = Linked::to_admin(&admin, "bea", "bea");
    // Of a shared chat they may ask a resume, and no other folder, whatever they were given.
    for (args, said) in [
        (json!({"id": "any"}), "share_none"),
        (json!({"id": "any", "cwd": "/"}), "sharer_only"),
    ] {
        let refused = bea.call("resume_agent", args).unwrap_err();
        assert!(refused.starts_with(said), "{refused}");
    }
    assert_eq!(
        bea.call("admin_secret_status", json!({})).unwrap(),
        json!({"providers": []})
    );
    let refused = bea
        .call(
            "admin_secret_reveal",
            json!({"scheme": "test", "vault": "v-agents", "item": "i-github",
                   "field": "password", "reason": ""}),
        )
        .unwrap_err();
    assert!(refused.starts_with("secrets_not_found"), "{refused}");
    {
        use std::io::{BufRead, Write};
        let runtime = PathBuf::from(admin.instance.var_os("XDG_RUNTIME_DIR").unwrap());
        let socket = runtime
            .join("vendetta/links")
            .join(super::people::admin())
            .join("bea.sock");
        let mut posing = std::os::unix::net::UnixStream::connect(socket).unwrap();
        posing
            .set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        posing
            .write_all(
                format!(
                    "{}\n",
                    json!({"type": "request", "id": 1, "method": "hello",
                           "params": {"plugin": "peer:ana", "protocol": 1}})
                )
                .as_bytes(),
            )
            .unwrap();
        let mut said = String::new();
        let _ = std::io::BufReader::new(posing).read_line(&mut said);
        assert!(said.is_empty(), "bea's socket called as ana said {said}");
    }

    // Unsharing and sharing again apply to her next call on the same link.
    share("person:ana", "vault:test://Agents", false).unwrap();
    let gone = reveal(&mut link, "v-agents", "i-github", None).unwrap_err();
    assert!(gone.starts_with("secrets_not_found"), "{gone}");
    let gone = save(&mut link, "v-agents", "Second").unwrap_err();
    assert!(gone.starts_with("secrets_not_found"), "{gone}");
    let status = link.call("admin_secret_status", json!({})).unwrap();
    assert_eq!(ids(&status), ["v-shared"]);
    share("person:ana", "vault:test://Agents", true).unwrap();
    assert!(
        reveal(&mut link, "v-agents", "i-github", None).unwrap()["value"] == github.as_str(),
        "not the item's value after sharing again"
    );

    // The admin's audit has her reveals and saves, with her name and her agent as hers.
    let audit = |worker: &Worker, owner: &Agent| -> Vec<Value> {
        worker
            .as_agent(owner, "secret_audit", json!({"limit": 50}))
            .unwrap()["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let hers: Vec<Value> = audit(&admin, &owner)
        .into_iter()
        .filter(|entry| entry["person"] == "ana")
        .collect();
    for action in ["reveal", "save"] {
        assert!(
            hers.iter().any(|entry| entry["action"] == action),
            "{hers:?}"
        );
    }
    let revealed = hers
        .iter()
        .find(|entry| entry["action"] == "reveal" && entry["outcome"] == "ok")
        .unwrap();
    assert_eq!(
        (&revealed["actor"]["person"], &revealed["actor"]["title"]),
        (&json!("ana"), &json!("Release"))
    );
    assert_eq!(
        revealed["actor"]["conversation_key"],
        format!("vendetta:peer:v1/3:ana/{}:{THEIR_KEY}", THEIR_KEY.len())
    );
    assert_eq!(
        (&revealed["program"], &revealed["items"][0]["title"]),
        (&json!("gh"), &json!("GitHub PAT"))
    );

    // Ana's own worker lists the admin's provider with what she gets, seen by
    // her agents, and searches and reveals through it; both audits have it.
    let her = ana.owner();
    let theirs = |method: &str, params: Value| ana.as_agent(&her, method, params);
    let mut listed = Vec::new();
    wait("ana's worker lists the admin's provider", || {
        listed = theirs("secret_status", json!({})).unwrap()["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|provider| provider["plugin"] == "admin")
            .cloned()
            .collect();
        !listed.is_empty()
    });
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["scheme"], "test");
    assert_eq!(
        listed[0]["status"]["vaults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|vault| vault["id"].clone())
            .collect::<Vec<_>>(),
        [json!("v-agents"), json!("v-shared")]
    );
    assert_eq!(listed[0]["agent_vaults"], json!(["v-agents", "v-shared"]));
    assert!(listed[0]["status"].get("account").is_none(), "{listed:?}");
    let found = |query: &str| -> Vec<String> {
        theirs("secret_search", json!({"query": query})).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|found| found["item"]["title"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(found("GitHub"), ["GitHub PAT"]);
    assert!(found("Bank").is_empty());
    assert_eq!(found("wiki"), ["Team wiki"]);
    let before = vault.calls("reveal").len();
    let revealed = theirs(
        "secret_reveal",
        json!({"references": ["test://Agents/GitHub PAT"], "reason": "from her worker"}),
    )
    .unwrap();
    assert!(
        revealed["values"][0]["value"] == github.as_str(),
        "not the item's value"
    );
    assert_eq!(told(before), [json!("Shared with ana: from her worker")]);
    let refused = theirs(
        "secret_reveal",
        json!({"references": ["test://Personal/Bank"], "any_vault": true}),
    )
    .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("secrets_not_found"),
        "{refused:#}"
    );
    assert!(
        audit(&ana, &her)
            .iter()
            .any(|entry| entry["action"] == "reveal"
                && entry["outcome"] == "ok"
                && entry["items"][0]["title"] == "GitHub PAT"
                && entry.get("person").is_none()),
        "ana's audit has no reveal of hers"
    );
    wait("the admin's audit has ana's own reveal", || {
        audit(&admin, &owner).iter().any(|entry| {
            entry["person"] == "ana"
                && entry["actor"] == json!({"kind": "owner"})
                && entry["action"] == "reveal"
        })
    });

    // No value in the admin's state, hers within it.
    let mut values: Vec<String> = vault.values().into_iter().map(|(_, value)| value).collect();
    values.push(SAVED.into());
    let mut folders = vec![state.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                let text =
                    String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned();
                assert!(
                    !text.contains(MARKER) || !values.iter().any(|value| text.contains(value)),
                    "a value in {}",
                    path.display()
                );
            }
        }
    }
}
