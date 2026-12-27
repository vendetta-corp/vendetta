//! Secrets tests for agent grants, scopes, limits, expiry, and auditing.

use super::super::*;
use super::{Asker, PLUGIN, SCHEME, Vault};

/// Agents and secrets (once `tests/secrets_agents.py`, nightly for a
/// restart, the `secrets` event, and the upkeep's pruning): agents see and
/// ask only in `agent_vaults`; each scope covers whom it says; only the
/// owner decides, and the owner or the grant's agent revokes; YOLO, the
/// owner's own reveal, limits, a provider down or locked, a project grant's
/// end, a new conversation, and the audit.
#[test]
fn agents_read_secrets_as_their_grants_say() {
    // A project grant's minute, so one ends in seconds.
    const MINUTE_MS: i64 = 1000;
    // SAFETY: before any thread of this test's process starts.
    unsafe { std::env::set_var("VENDETTA_TEST_SECRETS_MINUTE_MS", MINUTE_MS.to_string()) };
    const GITHUB: &str = "test://Agents/GitHub PAT";
    const NPM: &str = "test://Agents/npm/token";
    const KUBE: &str = "test://Agents/k8s/config";
    const CLOUDFLARE: &str = "test://Agents/Cloudflare deploy";
    const SLASH: &str = "test://Agents/CI%2FCD";
    const BANK: &str = "test://Personal/Bank";
    let world = World::new();
    let mut vault = Some(Vault::serve());
    world.trust();
    let alpha = world.project("alpha");
    let (a1, a2) = (world.spawn(&alpha, "a1"), world.spawn(&alpha, "a2"));
    let b1 = world.spawn(&world.project("beta"), "b1");
    let owner = |method: &str, params: Value| world.secret(None, method, params).unwrap();
    let call =
        |agent: &Agent, method: &str, params: Value| world.secret(Some(agent), method, params);
    let error = |result: anyhow::Result<Value>| format!("{:#}", result.expect_err("refused"));
    let policy = |policy: Value| {
        owner("secret_policy_set", json!({"policy": policy}));
    };
    let visible = json!({"agent_vaults": ["test://Agents"]});
    let reset = |vault: &Option<Vault>| world.reset_secrets(vault.as_ref().unwrap());
    let value = |reference: &str| vault.as_ref().unwrap().value(reference);
    // The values an answer holds, each the one its reference names.
    let read = |answer: &Value| {
        for entry in answer["values"].as_array().unwrap() {
            let reference = entry["reference"].as_str().unwrap();
            assert!(
                entry["value"] == value(reference).as_str(),
                "another value for {reference}"
            );
        }
        answer["granted"].clone()
    };
    let reveal = |agent: &Agent, references: &[&str]| {
        call(
            agent,
            "secret_reveal",
            json!({"references": references, "wait_ms": 50}),
        )
    };
    let asks = |agent: &Agent, reference: &str| {
        error(call(
            agent,
            "secret_reveal",
            json!({"references": [reference], "wait_ms": 50}),
        ))
    };
    let request = |agent: &Agent, reference: &str| {
        call(
            agent,
            "secret_request",
            json!({"references": [reference], "wait_ms": 50}),
        )
    };
    let decide = |agent: &Agent, choice: Value| {
        let request = world.request_of(agent);
        let mut params = json!({"request": request["id"], "allow": true});
        params
            .as_object_mut()
            .unwrap()
            .extend(choice.as_object().unwrap().clone());
        (request, owner("secret_decide", params))
    };
    let grants = |agent: Option<&Agent>| -> Vec<Value> {
        world.secret(agent, "secret_grants", json!({})).unwrap()["grants"]
            .as_array()
            .unwrap()
            .clone()
    };
    let audit = || {
        owner("secret_audit", json!({"limit": 1000}))["entries"]
            .as_array()
            .unwrap()
            .clone()
    };
    let first_reveal = || {
        audit()
            .into_iter()
            .find(|entry| entry["action"] == "reveal" && entry["outcome"] == "ok")
            .unwrap()
    };
    // A call on a thread of its own, as one that waits while the owner decides.
    let waiting = |agent: &Agent, method: &'static str, params: Value| {
        let who = world.who(Asker::Agent(agent)).unwrap();
        vendetta_instance::spawn(move || {
            vendetta_secrets::methods::serve(
                vendetta_people::secrets::worker(),
                method,
                params,
                Ok(who),
                &std::sync::atomic::AtomicBool::new(false),
            )
        })
    };

    // Agents see, search, and ask only in agent_vaults; outside them is not found, no card.
    reset(&vault);
    let test_provider = |status: Value| {
        status["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["scheme"] == SCHEME)
            .cloned()
            .unwrap()
    };
    let provider = test_provider(call(&a1, "secret_status", json!({})).unwrap());
    assert!(
        provider["plugin"] == PLUGIN && provider["agent_vaults"] == json!([]),
        "{provider}"
    );
    assert_eq!(
        provider["status"]["vaults"],
        json!([]),
        "an agent sees vaults agent_vaults does not name"
    );
    let found = |agent: &Agent, query: &str| -> Vec<Value> {
        call(agent, "secret_search", json!({"query": query})).unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(found(&a1, "github"), Vec::<Value>::new());
    let references = |items: Vec<Value>| {
        items
            .iter()
            .map(|item| item["reference"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        references(
            owner("secret_search", json!({"query": "bank"}))["items"]
                .as_array()
                .unwrap()
                .clone()
        ),
        [json!(BANK)]
    );
    policy(visible.clone());
    let provider = test_provider(call(&a1, "secret_status", json!({})).unwrap());
    assert_eq!(provider["agent_vaults"], json!(["v-agents"]), "{provider}");
    assert_eq!(
        provider["status"]["vaults"][0]["name"], "Agents",
        "{provider}"
    );
    assert_eq!(
        provider["status"]["vaults"].as_array().unwrap().len(),
        1,
        "{provider}"
    );
    let github = found(&a1, "github");
    assert_eq!(references(github.clone()), [json!(GITHUB)]);
    assert_eq!(github[0]["item"]["fields"], json!(["password"]));
    assert!(
        !json!(github).to_string().contains("\"value\""),
        "a search showed a value"
    );
    assert_eq!(found(&a1, "bank"), Vec::<Value>::new());
    assert_eq!(
        found(&a1, "example.invalid")[0]["item"]["title"],
        "Cloudflare deploy"
    );
    for reference in [BANK, "test://v-personal/i-bank", "test://Shared/Team wiki"] {
        assert!(
            error(request(&a1, reference)).starts_with("secrets_not_found"),
            "{reference}"
        );
        assert!(
            asks(&a1, reference).starts_with("secrets_not_found"),
            "{reference}"
        );
    }
    assert_eq!(
        world.secret_requests(),
        Vec::<Value>::new(),
        "a reference outside made a card"
    );
    policy(json!({"agent_vaults": ["test://*"]}));
    assert_eq!(references(found(&a1, "bank")), [json!(BANK)]);
    assert!(error(request(&a1, "test://Agents/Duplicate")).starts_with("secrets_ambiguous"));
    assert!(error(request(&a1, "other://Agents/x")).starts_with("secrets_unavailable"));

    // A request shows the card and waits; a session grant covers that conversation alone.
    reset(&vault);
    policy(visible.clone());
    let asked = call(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "reason": "publish v1.2",
        "command": ["gh", "release", "create", "v1.2"], "wait_ms": 50}),
    )
    .unwrap();
    assert!(
        asked["state"] == "pending" && asked["request"].is_string(),
        "{asked}"
    );
    let [card] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert!(
        card["id"] == asked["request"] && card["access"] == "read",
        "{card}"
    );
    let requester = &card["requester"];
    assert!(
        requester["kind"] == "agent" && requester["conversation_key"] == a1.key().as_str(),
        "{requester}"
    );
    assert!(
        requester["project"] == "alpha" && requester["provider"] == "fixture",
        "{requester}"
    );
    let item = &card["items"][0];
    assert_eq!(
        [
            &item["reference"],
            &item["vault"],
            &item["title"],
            &item["kind"],
            &item["field"]
        ],
        [
            &json!(GITHUB),
            &json!("Agents"),
            &json!("GitHub PAT"),
            &json!("login"),
            &json!("password")
        ]
    );
    assert!(
        card["reason"] == "publish v1.2"
            && card["command"]
                .as_str()
                .unwrap()
                .contains("gh release create v1.2")
    );
    let mut scopes: Vec<&str> = card["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert_eq!(scopes[0], "session");
    scopes.sort();
    assert_eq!(scopes, ["always", "once", "project", "session"]);
    assert_eq!(
        card["expires_ms"].as_i64().unwrap() - card["at_ms"].as_i64().unwrap(),
        10 * 60 * 1000
    );
    assert!(
        vault.as_ref().unwrap().calls("reveal").is_empty(),
        "a value was read before the owner decided"
    );
    // A call waiting on the request returns when the owner decides.
    let pending = waiting(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "request": asked["request"], "wait_ms": 60000}),
    );
    // sleep-ok: the call is under way and waiting before the owner decides; nothing shows it.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let decided = owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true}),
    );
    let answered = pending.join().unwrap().unwrap();
    assert_eq!(answered["state"], "granted", "{answered}");
    let by_grant = json!({"by": "grant", "grant": decided["grant"]});
    assert_eq!(answered["granted"], by_grant);
    assert_eq!(read(&reveal(&a1, &[GITHUB]).unwrap()), by_grant);
    let [grant] = <[Value; 1]>::try_from(grants(None)).unwrap();
    assert!(
        grant["id"] == decided["grant"] && grant["scope"] == "session",
        "{grant}"
    );
    assert_eq!(
        grant["subject"],
        json!({"kind": "conversation", "key": a1.key()})
    );
    assert!(
        grant["access"] == "read" && grant["request"] == card["id"],
        "{grant}"
    );
    let granted = &grant["items"][0];
    assert_eq!(
        [
            &granted["scheme"],
            &granted["vault_id"],
            &granted["item_id"],
            &granted["field"]
        ],
        [
            &json!("test"),
            &json!("v-agents"),
            &json!("i-github"),
            &json!("password")
        ]
    );
    let lasts = grant["expires_ms"].as_i64().unwrap() - grant["created_ms"].as_i64().unwrap();
    assert!(lasts <= 7 * 24 * 60 * 60 * 1000, "{grant}");
    assert!(
        asks(&a2, GITHUB).starts_with("secrets_pending"),
        "a session grant reached another conversation"
    );
    assert!(asks(&a1, "test://Agents/GitHub PAT/username").starts_with("secrets_no_field"));
    let [other] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert_eq!(other["requester"]["conversation_key"], a2.key().as_str());
    owner(
        "secret_decide",
        json!({"request": other["id"], "allow": false}),
    );

    // The owner denies a request and the agent learns it by its id.
    reset(&vault);
    policy(visible.clone());
    let asked = request(&a1, CLOUDFLARE).unwrap();
    let (_, decided) = decide(&a1, json!({"allow": false}));
    assert!(decided["grant"].is_null(), "{decided}");
    let again = call(
        &a1,
        "secret_request",
        json!({"references": [CLOUDFLARE], "request": asked["request"], "wait_ms": 50}),
    )
    .unwrap();
    assert_eq!(again["state"], "denied", "{again}");
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    call(
        &a1,
        "secret_request",
        json!({"references": [CLOUDFLARE], "request": "nonexistent", "wait_ms": 50}),
    )
    .expect_err("a request that is none");

    // A once grant covers one call.
    reset(&vault);
    policy(visible.clone());
    let pending = waiting(
        &a1,
        "secret_reveal",
        json!({"references": [CLOUDFLARE], "wait_ms": 60000}),
    );
    let (card, _) = decide(&a1, json!({"scope": "once"}));
    read(&pending.join().unwrap().unwrap());
    assert!(
        asks(&a1, CLOUDFLARE).starts_with("secrets_pending"),
        "a once grant covered a second call"
    );
    assert!(
        !grants(None)
            .iter()
            .any(|grant| grant["scope"] == "once" && grant["request"] == card["id"]),
        "a once grant outlived its call"
    );

    // A project grant covers its project's agents for its minutes.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, NPM);
    let card = world.request_of(&a1);
    world
        .secret(
            None,
            "secret_decide",
            json!({"request": card["id"], "allow": true, "scope": "project",
                                              "minutes": 7 * 24 * 60 + 1}),
        )
        .expect_err("a project grant over a week");
    // As `vendetta secret decide` decides and says it.
    let args = json!({"request": card["id"], "allow": true, "scope": "project", "minutes": 5});
    let said = vendetta_secrets::cli::decide(
        &|method, params| world.secret(None, method, params),
        serde_json::from_value(args).unwrap(),
        |label| panic!("asked for {label}"),
    )
    .unwrap()
    .outcome;
    let decided = json!({"grant": said
        .strip_prefix("Allowed: grant ")
        .and_then(|grant| grant.strip_suffix('.'))
        .unwrap_or_else(|| panic!("{said}"))});
    let grant = grants(None)
        .into_iter()
        .find(|grant| grant["id"] == decided["grant"])
        .unwrap();
    assert!(
        grant["subject"]["kind"] == "project" && grant["subject"]["name"] == "alpha",
        "{grant}"
    );
    assert_eq!(
        grant["expires_ms"].as_i64().unwrap() - grant["created_ms"].as_i64().unwrap(),
        5 * MINUTE_MS
    );
    assert_eq!(
        read(&reveal(&a2, &[NPM]).unwrap()),
        json!({"by": "grant", "grant": grant["id"]})
    );
    assert!(
        asks(&b1, NPM).starts_with("secrets_pending"),
        "a project grant reached another project"
    );
    owner(
        "secret_decide",
        json!({"request": world.request_of(&b1)["id"], "allow": false}),
    );

    // An always decision is an allow entry for the item and project, removed in the policy.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, KUBE);
    decide(&a1, json!({"scope": "always"}));
    let app = owner("secret_policy", json!({}))["app"].clone();
    let [entry] = <[Value; 1]>::try_from(app["allow"].as_array().unwrap().clone()).unwrap();
    assert!(
        [
            KUBE,
            "test://Agents/k8s",
            "test://v-agents/i-kube/config",
            "test://v-agents/i-kube"
        ]
        .contains(&entry["item"].as_str().unwrap()),
        "{entry}"
    );
    assert_eq!(entry["projects"], json!(["alpha"]), "{entry}");
    assert_eq!(read(&reveal(&a2, &[KUBE]).unwrap()), json!({"by": "allow"}));
    assert!(
        asks(&b1, KUBE).starts_with("secrets_pending"),
        "an allow entry reached another project"
    );
    owner(
        "secret_decide",
        json!({"request": world.request_of(&b1)["id"], "allow": false}),
    );
    policy(visible.clone());
    assert!(
        asks(&a2, KUBE).starts_with("secrets_pending"),
        "a removed allow entry still reads"
    );

    // The owner, or the agent whose grant it is, revokes it; another agent cannot.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let (_, mine) = decide(&a1, json!({}));
    let _ = request(&b1, GITHUB);
    let (_, theirs) = decide(&b1, json!({}));
    let ids = |grants: Vec<Value>| {
        grants
            .iter()
            .map(|grant| grant["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(grants(Some(&a1))), [mine["grant"].clone()]);
    assert_eq!(ids(grants(Some(&b1))), [theirs["grant"].clone()]);
    call(&b1, "secret_revoke", json!({"grant": mine["grant"]})).expect_err("b1 revoked a1's grant");
    assert_eq!(read(&reveal(&a1, &[GITHUB]).unwrap())["by"], "grant");
    call(&a1, "secret_revoke", json!({"grant": mine["grant"]})).unwrap();
    assert!(
        asks(&a1, GITHUB).starts_with("secrets_pending"),
        "a revoked grant still reads"
    );
    owner("secret_revoke", json!({"grant": theirs["grant"]}));
    assert!(asks(&b1, GITHUB).starts_with("secrets_pending"));
    assert_eq!(grants(None), Vec::<Value>::new());

    // Only the owner decides, not an agent or a script; no agent uses another's request.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let card = world.request_of(&a1);
    for (method, params) in [
        (
            "secret_decide",
            json!({"request": card["id"], "allow": true}),
        ),
        ("secret_requests", json!({})),
        ("secret_audit", json!({})),
        ("secret_policy", json!({})),
        ("secret_policy_set", json!({"policy": {"yolo": true}})),
    ] {
        call(&a1, method, params.clone()).expect_err(method);
        world
            .secret_as(Asker::Script, method, params)
            .expect_err(method);
    }
    assert_eq!(
        owner("secret_policy", json!({}))["effective"]["yolo"],
        false
    );
    assert_eq!(ids(world.secret_requests()), [card["id"].clone()]);
    let stolen = error(call(
        &b1,
        "secret_request",
        json!({"references": [GITHUB], "request": card["id"], "wait_ms": 50}),
    ));
    assert!(stolen.starts_with("secrets_not_found"), "{stolen}");
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true, "scope": "once"}),
    );
    let stolen = error(call(
        &b1,
        "secret_reveal",
        json!({"references": [GITHUB], "request": card["id"], "wait_ms": 50}),
    ));
    assert!(
        stolen.starts_with("secrets_not_found"),
        "b1 used a1's request"
    );

    // YOLO grants every request at once, in the visible vaults only, audited.
    reset(&vault);
    policy(json!({"yolo": true}));
    assert_eq!(
        found(&a1, "github"),
        Vec::<Value>::new(),
        "YOLO widened visibility"
    );
    assert!(asks(&b1, CLOUDFLARE).starts_with("secrets_not_found"));
    policy(json!({"yolo": true, "agent_vaults": ["test://Agents"]}));
    assert_eq!(
        read(&reveal(&b1, &[CLOUDFLARE]).unwrap()),
        json!({"by": "yolo"})
    );
    assert_eq!(
        call(&a1, "secret_request", json!({"references": [NPM]})).unwrap()["granted"],
        json!({"by": "yolo"})
    );
    assert!(
        asks(&b1, BANK).starts_with("secrets_not_found"),
        "YOLO reached a vault agents do not see"
    );
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    assert_eq!(call(&a1, "secret_status", json!({})).unwrap()["yolo"], true);
    let entry = first_reveal();
    assert!(
        entry["granted"] == json!({"by": "yolo"})
            && entry["actor"]["conversation_key"] == b1.key().as_str(),
        "{entry}"
    );

    // The owner's reveal needs no card in agents' vaults and any_vault elsewhere; a script's is refused.
    reset(&vault);
    policy(visible.clone());
    assert_eq!(
        read(&owner("secret_reveal", json!({"references": [GITHUB]}))),
        json!({"by": "owner"})
    );
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let entry = first_reveal();
    assert!(
        entry["actor"] == json!({"kind": "owner"}) && entry["granted"] == json!({"by": "owner"}),
        "{entry}"
    );
    let hidden = error(world.secret(
        None,
        "secret_reveal",
        json!({"references": [BANK], "wait_ms": 50}),
    ));
    assert!(hidden.starts_with("secrets_pending"), "{hidden}");
    let [card] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert!(
        card["requester"] == json!({"kind": "owner"}) && card["scopes"] == json!(["once"]),
        "{card}"
    );
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": false}),
    );
    let any = owner(
        "secret_reveal",
        json!({"references": [BANK], "any_vault": true}),
    );
    assert_eq!(read(&any), json!({"by": "any_vault"}));
    let refused = error(call(
        &a1,
        "secret_reveal",
        json!({"references": [BANK], "any_vault": true, "wait_ms": 50}),
    ));
    assert!(
        refused.starts_with("secrets_not_found") || refused.starts_with("owner_only"),
        "an agent used any_vault"
    );
    world
        .secret_as(
            Asker::Script,
            "secret_reveal",
            json!({"references": [GITHUB]}),
        )
        .expect_err("a script read");

    // At most 8 references; reasons and commands cut to 200 characters.
    reset(&vault);
    policy(visible.clone());
    let nine = [
        GITHUB,
        NPM,
        KUBE,
        CLOUDFLARE,
        SLASH,
        "test://Agents/Deploy key/private_key",
        "test://Agents/Too big",
        "test://v-agents/i-github",
        "test://v-agents/i-npm/token",
    ];
    call(
        &a1,
        "secret_request",
        json!({"references": nine, "wait_ms": 50}),
    )
    .expect_err("nine references");
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let _ = call(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "reason": "r".repeat(300),
        "command": ["x".repeat(300)], "wait_ms": 50}),
    );
    let card = world.request_of(&a1);
    assert!(
        card["reason"].as_str().unwrap().len() <= 200
            && card["command"].as_str().unwrap().len() <= 200,
        "{card}"
    );
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true, "scope": "once"}),
    );
    let refused = asks(&a1, "test://Agents/Too big");
    assert!(
        refused.starts_with("secrets_too_large") || refused.starts_with("secrets_pending"),
        "{refused}"
    );
    let entry = audit()
        .into_iter()
        .find(|entry| entry["reason"].is_string())
        .unwrap();
    assert!(entry["reason"].as_str().unwrap().len() <= 200, "{entry}");

    // A new conversation in the same process (/clear) has no grant.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let (_, decided) = decide(&a1, json!({}));
    let before = a1.key();
    world.status(&a1, json!({"session_id": "a1-cleared"}));
    let cleared = vendetta_protocol::conversation_key(
        "",
        vendetta_layers_testing::fixture::ID,
        0,
        "",
        "a1-cleared",
    );
    wait("the worker takes the new conversation", || {
        world
            .listed(&a1)
            .is_some_and(|listed| listed["conversation_key"] == cleared.as_str())
    });
    assert!(
        asks(&a1, GITHUB).starts_with("secrets_pending"),
        "a new conversation kept the old grant"
    );
    let [grant] = <[Value; 1]>::try_from(grants(None)).unwrap();
    assert!(
        grant["id"] == decided["grant"] && grant["subject"]["key"] == before.as_str(),
        "{grant}"
    );

    // With the provider down, a call naming 8 references fails within one wait.
    reset(&vault);
    policy(visible.clone());
    drop(vault.take());
    let many = [
        GITHUB,
        NPM,
        KUBE,
        CLOUDFLARE,
        SLASH,
        "test://Agents/Deploy key/private_key",
        "test://v-agents/i-github",
        "test://v-agents/i-npm/token",
    ];
    let started = std::time::Instant::now();
    let refused = error(call(
        &a1,
        "secret_request",
        json!({"references": many, "wait_ms": 50}),
    ));
    assert!(refused.starts_with("secrets_unavailable"), "{refused}");
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(60),
        "8 references with no provider took {took:?}"
    );
    vault = Some(Vault::serve());

    // A locked provider is locked for agents and in status.
    reset(&vault);
    policy(visible.clone());
    vault.as_ref().unwrap().set_state("locked");
    let searched = call(&a1, "secret_search", json!({"query": "github"}));
    assert!(
        searched.as_ref().map_or_else(
            |error| format!("{error:#}").starts_with("secrets_locked"),
            |answer| answer["items"] == json!([])
        ),
        "{searched:?}"
    );
    assert!(error(request(&a1, GITHUB)).starts_with("secrets_locked"));
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    assert_eq!(
        test_provider(owner("secret_status", json!({})))["status"]["state"],
        "locked"
    );
    vault.as_ref().unwrap().set_state("ready");

    // A project grant ends after its minutes; the call refuses it while it is still stored.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a2, SLASH);
    let decided = owner(
        "secret_decide",
        json!({"request": world.request_of(&a2)["id"], "allow": true, "scope": "project", "minutes": 1}),
    );
    let grant = grants(None)
        .into_iter()
        .find(|grant| grant["id"] == decided["grant"])
        .unwrap();
    let ends = grant["expires_ms"].as_i64().unwrap();
    wait("the grant's minute passes", || {
        chrono::Utc::now().timestamp_millis() > ends + 100
    });
    assert!(
        asks(&a1, SLASH).starts_with("secrets_pending"),
        "a project grant outlived its minutes"
    );
    let stored: Value = serde_json::from_slice(
        &std::fs::read(vendetta_protocol_rt::state_directory().join("secrets/grants.json"))
            .unwrap(),
    )
    .unwrap();
    assert!(
        stored["grants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|stored| stored["id"] == grant["id"]),
        "the grant was pruned before the call: the call was not checked"
    );
    assert!(!ids(grants(None)).contains(&grant["id"]));

    // The audit records each step newest first, pages, and holds no value; nothing else does.
    let entries = audit();
    let actions: std::collections::BTreeSet<&str> = entries
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    for action in ["request", "allow", "deny", "reveal", "revoke", "policy"] {
        assert!(actions.contains(action), "{actions:?}");
    }
    let seqs: Vec<i64> = entries
        .iter()
        .map(|entry| entry["seq"].as_i64().unwrap())
        .collect();
    let mut sorted = seqs.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(seqs, sorted);
    let first = owner("secret_audit", json!({"limit": 2}));
    assert!(
        first["entries"].as_array().unwrap().len() == 2 && first["more"] == true,
        "{first}"
    );
    let last = first["entries"][1]["seq"].as_i64().unwrap();
    let older = owner("secret_audit", json!({"before": last, "limit": 2}));
    assert!(
        older["entries"][0]["seq"].as_i64().unwrap() < last,
        "{older}"
    );
    let keys: std::collections::BTreeSet<String> = entries
        .iter()
        .filter(|entry| entry["actor"]["kind"] == "agent")
        .map(|entry| {
            entry["actor"]["conversation_key"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert!(
        keys.contains(&a1.key()) && keys.contains(&b1.key()),
        "{keys:?}"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["actor"]["project"] == "alpha")
    );
    assert!(
        !json!(entries).to_string().contains("gh release"),
        "a command reached the audit"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["reason"] == "publish v1.2")
    );
    let path = vendetta_protocol_rt::state_directory().join("secrets/audit.jsonl");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
        0,
        "audit.jsonl is not private"
    );
    assert_eq!(
        world.leaks(vault.as_ref().unwrap(), &[]),
        Vec::<(PathBuf, String)>::new()
    );
}
