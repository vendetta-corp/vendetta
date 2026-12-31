//! Secrets tests for plugin role boundaries, provider trust, and web fills.

use super::super::*;
use super::{Asker, SCHEME, Vault};
use base64::Engine as _;

/// Which plugins may act for the owner on secrets (once `tests/secrets_roles.py`):
/// none decides, lists, reads the audit or policy, sets or confirms it, or
/// reads the owner's way; a shipped plugin's name whose table runs another
/// command reads its reference only once the owner confirms that.
#[test]
fn no_plugin_acts_for_the_owner_on_secrets() {
    const GITHUB: &str = "test://Agents/GitHub PAT";
    const TELEGRAM: &str = "test://Personal/Telegram bot";
    let world = World::new();
    let vault = Vault::serve();
    let disabled_telegram =
        format!("\n[plugins.telegram]\nenabled = false\ntoken = {{ secret = \"{TELEGRAM}\" }}\n");
    let base = "[plugins.approver]\ncommand = [\"/bin/true\"]\napproves_secrets = true\n\
                [plugins.plain]\ncommand = [\"/bin/true\"]\n";
    world.configure(&format!("{base}{disabled_telegram}"));
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "a1");

    // No plugin acts for the owner; a table claiming approves_secrets changes nothing.
    world.reset_secrets(&vault);
    world
        .secret(
            None,
            "secret_policy_set",
            json!({"policy": {"agent_vaults": ["test://Agents"]}}),
        )
        .unwrap();
    let _ = world.secret(
        Some(&agent),
        "secret_request",
        json!({"references": [GITHUB], "wait_ms": 300}),
    );
    let request = world.request_of(&agent);
    world.configure(&format!(
        "{base}{disabled_telegram}\n[secrets]\nyolo = true\n"
    ));
    let pending = world.config_pending();
    assert!(
        pending["hash"].is_string(),
        "turning YOLO on in config did not wait: {pending}"
    );
    let owners = [
        ("secret_requests", json!({})),
        ("secret_grants", json!({})),
        ("secret_audit", json!({})),
        ("secret_policy", json!({})),
        (
            "secret_policy_set",
            json!({"policy": {"yolo": true, "agent_vaults": ["test://*"]}}),
        ),
        (
            "secret_reveal",
            json!({"references": [GITHUB], "any_vault": true, "wait_ms": 300}),
        ),
        (
            "secret_reveal",
            json!({"references": [TELEGRAM], "any_vault": true, "wait_ms": 300}),
        ),
        ("secret_search", json!({"query": "bank"})),
        (
            "secret_decide",
            json!({"request": request["id"], "allow": true, "scope": "always"}),
        ),
        ("secret_policy_confirm", json!({"hash": pending["hash"]})),
    ];
    for plugin in ["approver", "plain"] {
        for (method, params) in &owners {
            world
                .secret_as(Asker::Plugin(plugin, false), method, params.clone())
                .expect_err(&format!("{plugin} called {method}"));
        }
    }
    let view = world.secret(None, "secret_policy", json!({})).unwrap();
    assert_eq!(view["effective"]["yolo"], false, "{view}");
    assert_eq!(
        view["app"]["agent_vaults"],
        json!(["test://Agents"]),
        "{view}"
    );
    assert_eq!(view["config_pending"]["hash"], pending["hash"], "{view}");
    world.configure(&format!("{base}{disabled_telegram}"));
    assert!(
        world.config_pending().is_null(),
        "turning YOLO off again did not apply at once"
    );
    let ids = |requests: Vec<Value>| requests.iter().map(|r| r["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(world.secret_requests()), [request["id"].clone()]);
    assert_eq!(
        world.secret(None, "secret_grants", json!({})).unwrap()["grants"],
        json!([])
    );
    assert!(vault.calls("reveal").is_empty(), "a plugin read a value");

    // A shipped plugin's name running another command waits for the owner.
    world.reset_secrets(&vault);
    world
        .secret(
            None,
            "secret_policy_set",
            json!({"policy": {"agent_vaults": ["test://Agents"]}}),
        )
        .unwrap();
    assert!(
        world.config_pending().is_null(),
        "the start left something pending"
    );
    world.configure(&format!(
        "{base}[plugins.telegram]\ncommand = [\"/bin/true\"]\ntoken = {{ secret = \"{TELEGRAM}\" }}\n"
    ));
    let pending = world.config_pending();
    let reference = pending["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["plugin"] == "telegram")
        .cloned()
        .unwrap_or_else(|| panic!("telegram's reference does not wait: {pending}"));
    assert!(
        reference["new"] == true && reference["command"].is_array(),
        "{reference}"
    );
    let telegram = Asker::Plugin("telegram", false);
    let config = |asker| world.secret_as(asker, "secret_config", json!({"reference": TELEGRAM}));
    let refused = format!(
        "{:#}",
        config(Asker::Plugin("telegram", false)).unwrap_err()
    );
    assert!(refused.starts_with("secrets_pending"), "{refused}");
    let _ = world.secret(
        Some(&agent),
        "secret_request",
        json!({"references": [GITHUB], "wait_ms": 300}),
    );
    let request = world.request_of(&agent);
    for (method, params) in [
        (
            "secret_decide",
            json!({"request": request["id"], "allow": true}),
        ),
        ("secret_requests", json!({})),
        ("secret_policy_set", json!({"policy": {"yolo": true}})),
        ("secret_policy_confirm", json!({"hash": pending["hash"]})),
    ] {
        world
            .secret_as(Asker::Plugin("telegram", false), method, params)
            .expect_err(&format!("telegram running another command called {method}"));
    }
    assert_eq!(world.config_pending()["hash"], pending["hash"]);
    let agent_requests: Vec<Value> = world
        .secret_requests()
        .into_iter()
        .filter(|r| r["requester"]["kind"] == "agent")
        .collect();
    assert_eq!(ids(agent_requests), [request["id"].clone()]);
    // Once the owner confirms that command, it reads its token, and still decides nothing.
    world
        .secret(
            None,
            "secret_policy_confirm",
            json!({"hash": pending["hash"]}),
        )
        .unwrap();
    let read = config(telegram).unwrap();
    assert!(
        read["value"] == vault.value(TELEGRAM).as_str(),
        "telegram read another value"
    );
    world
        .secret_as(
            Asker::Plugin("telegram", false),
            "secret_decide",
            json!({"request": request["id"], "allow": true}),
        )
        .expect_err("telegram decided");
    assert_eq!(world.leaks(&vault, &[]), Vec::<(PathBuf, String)>::new());
    // One that is there is found, though encoded and deep in a folder.
    let (label, value) = vault.values().remove(0);
    let folder = world.dir.path().join("agent/planted");
    std::fs::create_dir_all(&folder).unwrap();
    let planted = folder.join("notes");
    let encoded = base64::engine::general_purpose::STANDARD.encode(value);
    std::fs::write(&planted, format!("a line\n{encoded}\n")).unwrap();
    assert_eq!(world.leaks(&vault, &[]), [(planted, label)]);
}

/// `secret_caller` and `secret_fill` past the filler check (once
/// `tests/secrets_fill.py`, whose systemd units stay nightly): a forged token
/// names no agent; a page off the item's site is refused before any card; the
/// read takes YOLO, a card that names the page, or the grant it made; each
/// fill is audited with its origin; and no value is kept.
/// Sharing's views ask no password manager the owner has not trusted: a
/// provider's setting runs nothing before the owner confirms it.
#[test]
fn sharing_asks_no_provider_before_the_owner_trusts_it() {
    use vendetta_people::people::sharing::catalog;
    let world = World::new();
    let vault = Vault::serve();
    wait("the stand-in provider is served", || {
        vendetta_people::secrets::providers::served()
            .iter()
            .any(|(scheme, _)| scheme == SCHEME)
    });
    assert!(catalog::vaults(SCHEME).is_none());
    assert!(!catalog::available().passwords);
    assert_eq!(
        vault.calls(""),
        Vec::<Value>::new(),
        "an untrusted provider was asked"
    );
    world.trust();
    assert!(catalog::vaults(SCHEME).is_some());
    assert!(catalog::available().passwords);
}

/// The command a provider was started with decides, in the worker's own registry too.
#[test]
fn a_provider_serves_on_as_started_while_the_config_cant_be_read() {
    use vendetta_people::people::sharing::catalog;
    let world = World::new();
    let vault = Vault::serve();
    world.trust();
    assert!(catalog::vaults(SCHEME).is_some());
    std::fs::write(vendetta_people::secrets::config_path(), "[secrets\n").unwrap();
    assert!(catalog::vaults(SCHEME).is_some());
    let asked = vault.calls("").len();
    let table = toml::toml! { command = ["/opt/other"] };
    let other = vendetta_plugins::started::with(super::vault::PLUGIN, Some(table.into()));
    assert!(catalog::vaults(SCHEME).is_none());
    assert_eq!(vault.calls("").len(), asked);
    drop(other);
    assert!(catalog::vaults(SCHEME).is_some());
}

#[test]
fn a_fill_reads_for_a_live_agent_on_its_items_site_alone() {
    const GITHUB: &str = "test://Agents/GitHub PAT";
    let world = World::new();
    let vault = Vault::serve();
    world.configure("[secrets]\nagent_vaults = [\"test://Agents\"]\n");
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "a1");
    let fill = |caller: &str, origin: &str, extra: Value| {
        let mut params = json!({"caller": caller, "reference": GITHUB, "origin": origin,
                                "wait_ms": 0, "reason": "sign in"});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        world.fill(params)
    };
    let refused = |result: anyhow::Result<Value>, code: &str| {
        let error = format!("{:#}", result.expect_err(code));
        assert!(error.starts_with(code), "{error}");
    };
    let read = |result: anyhow::Result<Value>| {
        let answer = result.unwrap();
        assert!(
            answer["value"] == vault.value(GITHUB).as_str(),
            "another value was filled"
        );
        answer["granted"].clone()
    };
    let login = "https://github.com/login";

    // YOLO fills for a live agent; a forged token names none.
    world.reset_secrets(&vault);
    world
        .secret(None, "secret_policy_set", json!({"policy": {"yolo": true}}))
        .unwrap();
    let caller = world.caller_token(&agent);
    assert!(caller.starts_with("vc1."), "{caller}");
    refused(
        fill(
            &format!("{}AAA", &caller[..caller.len() - 3]),
            login,
            json!({}),
        ),
        "secrets_denied",
    );
    assert_eq!(read(fill(&caller, login, json!({}))), json!({"by": "yolo"}));

    // A page off the item's site is refused before any card.
    world.reset_secrets(&vault);
    let caller = world.caller_token(&agent);
    for page in [
        "https://github.com.example.invalid/login",
        "http://github.com/login",
        "https://example.invalid/",
    ] {
        refused(fill(&caller, page, json!({})), "secrets_origin");
    }
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let audit = |limit: u64| {
        world
            .secret(None, "secret_audit", json!({"limit": limit}))
            .unwrap()["entries"]
            .as_array()
            .unwrap()
            .clone()
    };
    let entry = &audit(1)[0];
    assert!(
        entry["outcome"] == "secrets_origin" && entry["program"] == "type_secret",
        "{entry}"
    );

    // A card names the page; its grant covers later fills; the audit has the origin.
    world.reset_secrets(&vault);
    let caller = world.caller_token(&agent);
    refused(fill(&caller, login, json!({})), "secrets_pending");
    let [request] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert_eq!(
        request["command"], "type_secret https://github.com",
        "{request}"
    );
    world
        .secret(
            None,
            "secret_decide",
            json!({"request": request["id"], "allow": true, "scope": "session"}),
        )
        .unwrap();
    read(fill(&caller, login, json!({"request": request["id"]})));
    assert_eq!(read(fill(&caller, login, json!({})))["by"], "grant");
    let entry = audit(200)
        .into_iter()
        .find(|entry| entry["action"] == "reveal" && entry["outcome"] == "ok")
        .unwrap();
    assert!(
        entry["origin"] == "https://github.com" && entry["program"] == "type_secret",
        "{entry}"
    );
    assert_eq!(
        entry["actor"]["conversation_key"],
        agent.key().as_str(),
        "{entry}"
    );
    assert_eq!(world.leaks(&vault, &[]), Vec::<(PathBuf, String)>::new());
}

/// A gateway session's target is the socket it came on, and the worker lets it
/// go on only for a token naming a running agent of that very target. A host
/// agent's token opens the host's (`agents`) and no sandbox's or person's; a
/// forged token opens nothing.
#[test]
fn a_caller_token_opens_only_its_own_targets_tools() {
    let world = World::new();
    let agent = world.spawn(&world.project("alpha"), "a1");
    let token = world.caller_token(&agent);
    let mut control = Control::new(world.terminals.clone()).owner(Owner::Always);
    let host = vendetta_people::claude_proxy::HOST_TOOLS;
    let shop = vendetta_protocol::sandbox_target("shop");
    crate::control::server::tools_caller(&mut control, &token, host).unwrap();
    let refused = |control: &mut Control, token: &str, target: &str| {
        let error = crate::control::server::tools_caller(control, token, target)
            .expect_err(target)
            .to_string();
        assert!(error.starts_with("secrets_denied"), "{target}: {error}");
    };
    refused(&mut control, &token, &shop);
    refused(&mut control, &token, "person:alice");
    // One character changed in the signed part: never the real token.
    let mut forged: Vec<char> = token.chars().collect();
    let at = forged.len() - 10;
    forged[at] = if forged[at] == 'A' { 'B' } else { 'A' };
    let forged: String = forged.into_iter().collect();
    for target in [host, shop.as_str()] {
        refused(&mut control, &forged, target);
    }
}
