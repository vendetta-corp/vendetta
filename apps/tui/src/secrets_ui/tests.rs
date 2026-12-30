//! Tests for the chooser secrets dialog, prompts, and vault selection.

use super::*;
use std::sync::Mutex;

/// A read of one item and a save with a vault to pick, as `secret_requests`
/// lists them.
pub(crate) fn listed() -> Value {
    json!({"requests": [
        {"id": "r1", "access": "read", "at_ms": 1000, "expires_ms": 601_000,
            "requester": {"kind": "agent", "conversation_key": "c:one", "title": "First worker",
                "provider": "claude", "project": "web"},
            "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass",
                "vault": "Agents", "title": "GitHub PAT", "kind": "login", "field": "password"}],
            "reason": "publish v1.2", "command": "gh release create v1.2",
            "scopes": ["session", "once", "project", "always"]},
        {"id": "r2", "access": "save", "at_ms": 2000, "expires_ms": 602_000,
            "requester": {"kind": "agent", "conversation_key": "c:two", "title": "Second worker",
                "project": "api"},
            "save": {"provider": "Proton Pass", "scheme": "pass",
                "vault": {"id": "v1", "name": "Agents"}, "title": "Cloudflare deploy",
                "fields": ["password"],
                "vaults": [{"id": "v1", "name": "Agents"}, {"id": "v2", "name": "Deploys"}]},
            "scopes": ["session", "once", "project"]},
        {"id": "r3", "access": "read", "at_ms": 3000, "expires_ms": 603_000,
            "requester": {"kind": "agent", "conversation_key": "c:one"},
            "items": [{"reference": "pass://Agents/npm/token", "provider": "Proton Pass",
                "vault": "Agents", "title": "npm", "kind": "login", "field": "token"}],
            "scopes": ["session", "once", "project", "always"]},
    ]})
}

#[test]
fn each_asking_agent_shows_its_oldest_request() {
    let requests = parse(listed()).unwrap().requests;
    let asks = asks(&requests, &HashMap::new(), &HashSet::new());
    let one = &asks["c:one"];
    assert_eq!(one.request, "r1");
    assert_eq!(one.headline, "Asks for GitHub PAT");
    assert_eq!(one.place, "password · Agents · Proton Pass");
    assert_eq!(one.reason.as_deref(), Some("publish v1.2"));
    assert_eq!(one.command.as_deref(), Some("gh release create v1.2"));
    assert_eq!(
        one.answers,
        ["This session", "Deny", "Once", "Project, 8 h", "Always…"]
    );
    assert_eq!(one.more, 1);
    let two = &asks["c:two"];
    assert_eq!(two.headline, "Asks to save Cloudflare deploy");
    assert_eq!(two.place, "password · to Agents · Proton Pass");
    assert_eq!(
        two.answers,
        [
            "This session",
            "Deny",
            "Once",
            "Project, 8 h",
            "Other vault…"
        ]
    );
    // The owner's pick shows; a request answered here gives way to the next.
    let picked = HashMap::from([("r2".to_owned(), "v2".to_owned())]);
    let answered = HashSet::from(["r1".to_owned()]);
    let asks = super::asks(&requests, &picked, &answered);
    assert_eq!(asks["c:two"].place, "password · to Deploys · Proton Pass");
    assert_eq!(asks["c:one"].request, "r3");
    assert_eq!(asks["c:one"].more, 0);
}

#[test]
fn time_left_is_in_minutes() {
    assert_eq!(left(601_000, 1_000), "10 min left");
    assert_eq!(left(601_000, 541_500), "under a minute left");
    assert_eq!(left(601_000, 700_000), "expiring");
}

type Log = std::sync::Arc<Mutex<Vec<(String, Value)>>>;

fn recorder(reply: Result<Value, String>) -> (impl Fn(&str, Value) -> Result<Value, String>, Log) {
    let log = std::sync::Arc::new(Mutex::new(Vec::new()));
    let kept = log.clone();
    let call = move |method: &str, params: Value| {
        kept.lock().unwrap().push((method.to_owned(), params));
        reply.clone()
    };
    (call, log)
}

#[test]
fn decisions_name_the_scope_and_a_saves_vault() {
    let requests = parse(listed()).unwrap().requests;
    let (call, log) = recorder(Ok(json!({"grant": "g1"})));
    assert_eq!(
        decide(&call, &requests[0], Choice::Allow(Scope::Project), None).unwrap(),
        "Allowed GitHub PAT for web for 8 h."
    );
    assert_eq!(
        log.lock().unwrap()[0],
        (
            "secret_decide".into(),
            json!({"request": "r1", "allow": true, "scope": "project", "minutes": 480})
        )
    );
    let picked = "v2".to_owned();
    assert_eq!(
        decide(
            &call,
            &requests[1],
            Choice::Allow(Scope::Once),
            Some(&picked)
        )
        .unwrap(),
        "Allowed saving Cloudflare deploy to Deploys once."
    );
    assert_eq!(
        log.lock().unwrap()[1].1,
        json!({"request": "r2", "allow": true, "scope": "once", "vault": "v2"})
    );
    assert_eq!(
        decide(&call, &requests[0], Choice::Deny, None).unwrap(),
        "Denied GitHub PAT."
    );
    assert_eq!(
        log.lock().unwrap()[2].1,
        json!({"request": "r1", "allow": false})
    );
    // The vault choice picks; it decides nothing.
    assert!(decide(&call, &requests[1], Choice::Vault, None).is_err());
    assert_eq!(log.lock().unwrap().len(), 3);
}

#[test]
fn a_refusal_is_worded_for_the_owner() {
    let requests = parse(listed()).unwrap().requests;
    let (call, _) = recorder(Err("secrets_expired: request r1".into()));
    assert_eq!(
        decide(&call, &requests[0], Choice::Allow(Scope::Session), None).unwrap_err(),
        "That request expired before your answer."
    );
}

#[test]
fn a_decision_another_worker_may_have_taken_is_unknown_not_refused() {
    let mut requests = parse(listed()).unwrap().requests;
    let Actor::Agent(agent) = &mut requests[0].requester else {
        panic!("an agent asks");
    };
    agent.worker = Some("studio".into());
    let said = |error: &str| {
        let (call, _) = recorder(Err(error.into()));
        decide(&call, &requests[0], Choice::Deny, None).unwrap_err()
    };
    let unknown =
        "Whether studio took your answer is unknown. Its card stays while the request is open.";
    assert_eq!(
        said("worker_uncertain: the link ended; it may have been decided"),
        unknown
    );
    assert_eq!(said("Control request secret_decide failed: gone"), unknown);
    assert_eq!(
        said("worker_unreachable: studio is not linked to the coordinator now"),
        "Nothing was decided: studio cannot be reached now."
    );
    assert_eq!(
        said("secrets_unsealed: no key to seal it to"),
        "Nothing was sent: no key to seal it to."
    );
}

#[test]
fn a_silent_workers_requests_stay_until_their_time_is_up() {
    const STUDIO: &str = "00112233aabbccdd";
    const LAPTOP: &str = "ddccbbaa33221100";
    let shown = || {
        let mut requests = parse(listed()).unwrap().requests;
        for (request, worker) in requests.iter_mut().zip([STUDIO, LAPTOP]) {
            request.id = vendetta_protocol::worker_prompt(worker, &request.id);
        }
        requests
    };
    let answer = || {
        parse(json!({"requests": [], "unanswered": [
            {"id": STUDIO, "name": "studio", "why": "Not linked to the coordinator now"}],
            "withheld": "over ssh"}))
        .unwrap()
    };
    let now = shown()[0].expires_ms;
    let kept_at = |now| kept(answer(), shown(), now).requests;
    // The third is this worker's own, which it no longer lists.
    assert_eq!(kept_at(now - 1), shown()[..1]);
    assert_eq!(kept_at(now), []);
    assert_eq!(
        missing(&answer()),
        [
            "studio did not answer; what its agents ask for may be missing. \
             Not linked to the coordinator now",
            "over ssh"
        ]
    );
}

/// What waits in the settings of this worker and of `others`, as one card.
pub(crate) fn raised(others: Value) -> SecretRequest {
    serde_json::from_value(json!({"id": "r-own", "access": "confirm", "at_ms": 1000,
        "expires_ms": UNTIL_DECIDED_MS, "scopes": ["once"],
        "requester": {"kind": "worker", "name": "mac", "also": others},
        "confirm": {"subject": "owner_agents", "title": "settings from the coordinator", "hash": "h",
            "changes": [{"title": "harnesses.fixture.args (new)", "detail": "\"[\\\"--one\\\"]\""}]}}))
    .unwrap()
}

#[test]
fn what_waits_in_the_workers_settings_is_one_card_decided_on_each() {
    let two = raised(json!([{"request": "00112233aabbccdd.r-own", "name": "box"}]));
    assert_eq!(computers(&two), "mac and box");
    let listed = [raised(json!([])), two.clone()];
    let one = &asks(&listed[..1], &HashMap::new(), &HashSet::new())["worker:r-own"];
    assert_eq!(
        one.headline,
        "Asks you to confirm settings from the coordinator"
    );
    let ask = &asks(&listed[1..], &HashMap::new(), &HashSet::new())["worker:r-own"];
    assert_eq!(
        ask.headline,
        "Ask you to confirm settings from the coordinator"
    );
    assert_eq!(ask.answers, ["Read and confirm…", "Deny"]);
    assert_eq!(left(ask.expires_ms, 1000), "waits until you decide");

    let (call, log) = recorder(Ok(json!({})));
    let yes = Choice::Allow(Scope::Once);
    assert_eq!(
        decide(&call, &two, yes, None).unwrap(),
        "Confirmed settings from the coordinator."
    );
    assert_eq!(
        log.lock().unwrap()[0].1,
        json!({"request": "r-own", "allow": true, "scope": "once",
            "also": ["00112233aabbccdd.r-own"]})
    );
    let (call, _) = recorder(Ok(json!({"missed": [
        {"request": "00112233aabbccdd.r-own", "why": "not linked now"}]})));
    assert_eq!(
        decide(&call, &two, yes, None).unwrap(),
        "Confirmed settings from the coordinator, but not on box: not linked now"
    );
}

#[test]
fn an_ask_is_typed_then_sent_and_a_confirmation_lists_its_changes() {
    let requests = parse(json!({"requests": [
        {"id": "r4", "access": "ask", "at_ms": 1000, "expires_ms": 601_000,
            "requester": {"kind": "agent", "conversation_key": "c:one", "title": "First worker"},
            "ask": {"label": "GitHub 2FA code", "origin": "https://github.com"},
            "reason": "sign in", "command": "type_secret https://github.com",
            "scopes": ["once"]},
        {"id": "r5", "access": "confirm", "at_ms": 2000, "expires_ms": 602_000,
            "requester": {"kind": "agent", "conversation_key": "c:two", "title": "Second worker"},
            "confirm": {"title": "config's secrets", "hash": "h", "changes": [
                {"title": "pass://Builds", "detail": "Agents see this vault"}]},
            "scopes": ["once"]},
        {"id": "r6", "access": "confirm", "at_ms": 3000, "expires_ms": 603_000,
            "requester": {"kind": "agent", "conversation_key": "c:three", "title": "Third worker"},
            "confirm": {"subject": "owner_agents", "title": "what agents may do",
                "hash": "trust_project", "changes": [
                {"title": "trust_project (new)", "detail": "agents can trust a project's vendetta.toml"}]},
            "scopes": ["once"]},
    ]}))
    .unwrap()
    .requests;
    let asks = asks(&requests, &HashMap::new(), &HashSet::new());
    let one = &asks["c:one"];
    assert_eq!(one.headline, "Asks you for “GitHub 2FA code”");
    assert_eq!(one.place, "you type it · into https://github.com");
    assert_eq!(one.answers, ["Type it…", "Deny"]);
    let two = &asks["c:two"];
    assert_eq!(two.headline, "Asks you to confirm config's secrets");
    assert_eq!(two.details, ["pass://Builds: Agents see this vault"]);
    assert_eq!(two.answers, ["Read and confirm…", "Deny"]);
    let three = &asks["c:three"];
    assert_eq!(three.headline, "Asks you to confirm what agents may do");
    assert!(three.place.contains("in your place"), "{}", three.place);
    assert_eq!(
        three.details,
        ["trust_project (new): agents can trust a project's vendetta.toml"]
    );
    assert_eq!(three.answers, ["Read and confirm…", "Deny"]);

    let (call, log) = recorder(Ok(json!({})));
    // Typing opens first; nothing is sent without a value.
    assert!(decide(&call, &requests[0], Choice::Answer, None).is_err());
    assert_eq!(
        decide_with(
            &call,
            &requests[0],
            Choice::Answer,
            None,
            Some(SecretValue::new("fixture-482193".into()))
        )
        .unwrap(),
        "Sent “GitHub 2FA code”."
    );
    assert_eq!(
        log.lock().unwrap()[0].1,
        json!({"request": "r4", "allow": true, "value": "fixture-482193"})
    );
    assert_eq!(
        decide(&call, &requests[1], Choice::Allow(Scope::Once), None).unwrap(),
        "Confirmed config's secrets."
    );
    assert_eq!(
        decide(&call, &requests[0], Choice::Deny, None).unwrap(),
        "Denied “GitHub 2FA code”."
    );
    assert_eq!(
        log.lock().unwrap()[2].1,
        json!({"request": "r4", "allow": false})
    );
}
