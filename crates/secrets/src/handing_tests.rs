//! Answers whose caller may be out of reach. Every value here is a fixture.
use super::*;
use crate::tests::{Setup, VALUE, agent, code, decide, setup, stop, stored};
use serde_json::json;

const PAT: &str = "test://Agents/GitHub PAT";

fn owner_types(setup: &Setup, request: &str) {
    let answer = DecideArgs {
        request: request.into(),
        allow: true,
        scope: None,
        minutes: None,
        vault: None,
        value: Some(SecretValue::new(VALUE.into())),
        also: Vec::new(),
    };
    setup.secrets.decide(&Who::Owner, &answer).unwrap();
}

fn call<'a>(
    setup: &'a Setup,
    method: &str,
    request: Option<&str>,
    stop: &AtomicBool,
) -> Handing<'a> {
    let params = match method {
        "secret_ask" => json!({"label": "PIN", "wait_ms": 0, "request": request}),
        _ => json!({"references": [PAT], "wait_ms": 0, "request": request}),
    };
    methods::serve_handing(
        &setup.secrets,
        method,
        params,
        &Who::Agent(agent("c1")),
        stop,
    )
}

/// The card a call leaves behind.
fn card(setup: &Setup, method: &str) -> String {
    let mut first = call(setup, method, None, &stop());
    let said = first.answer(&stop()).unwrap_err().to_string();
    assert!(said.starts_with("secrets_pending"), "{said}");
    said.rsplit(' ').next().unwrap().to_owned()
}

/// How the reads and typed values in the audit went, oldest first.
fn outcomes(setup: &Setup) -> Vec<String> {
    let (entries, _) = setup.secrets.audit_page(None, None).unwrap();
    let reveals = entries
        .into_iter()
        .filter(|entry| entry.action == AuditAction::Reveal);
    let mut outcomes: Vec<_> = reveals.map(|entry| entry.outcome).collect();
    outcomes.reverse();
    outcomes
}

fn told(setup: &Setup) -> usize {
    setup.notices.lock().unwrap().len()
}

fn reveals(setup: &Setup) -> usize {
    setup.calls.lock().unwrap().reveal
}

#[test]
fn a_typed_value_stays_on_its_card_until_a_call_has_it() {
    let setup = setup();
    let id = card(&setup, "secret_ask");
    owner_types(&setup, &id);
    let before = told(&setup);
    let mut handing = call(&setup, "secret_ask", Some(&id), &stop());
    assert_eq!(handing.answer(&stop()).unwrap(), json!({"value": VALUE}));
    handing.back();
    assert_eq!(outcomes(&setup), ["sent"], "nobody has it");
    // Its call goes: the agent is told, and the next one takes it.
    handing.missed();
    assert_eq!(told(&setup), before + 1);
    let mut next = call(&setup, "secret_ask", Some(&id), &stop());
    assert_eq!(next.answer(&stop()).unwrap(), json!({"value": VALUE}));
    next.taken();
    let failed = ErrorCode::Failed.as_str();
    assert_eq!(outcomes(&setup), ["sent", failed, "sent", "ok"]);
    let mut late = call(&setup, "secret_ask", Some(&id), &stop());
    let late = late.answer(&stop()).unwrap_err().to_string();
    assert!(late.contains("used already"), "{late}");
    assert!(!stored(&setup).contains(VALUE));
}

#[test]
fn a_typed_value_waiting_for_a_link_goes_when_its_card_drops_it() {
    let setup = setup();
    let id = card(&setup, "secret_ask");
    owner_types(&setup, &id);
    let mut handing = call(&setup, "secret_ask", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    handing.back();
    setup
        .secrets
        .upkeep(now_ms() + vendetta_protocol::secrets::ANSWER_KEPT_MS);
    let gone = handing.answer(&stop()).unwrap_err().to_string();
    assert!(gone.starts_with("secrets_expired"), "{gone}");
    assert!(!gone.contains("used"), "nobody used it: {gone}");
    assert_eq!(outcomes(&setup), ["sent", ErrorCode::Expired.as_str()]);
    let before = told(&setup);
    handing.missed();
    assert_eq!(told(&setup), before, "there is nothing to pick up");
}

#[test]
fn an_answer_that_may_have_arrived_is_used_and_never_audited_ok() {
    let setup = setup();
    let id = card(&setup, "secret_ask");
    owner_types(&setup, &id);
    let mut handing = call(&setup, "secret_ask", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    handing.unsure();
    assert_eq!(outcomes(&setup), ["sent", ErrorCode::Failed.as_str()]);
    let mut again = call(&setup, "secret_ask", Some(&id), &stop());
    assert_eq!(code(again.answer(&stop())), Some(ErrorCode::Expired));
}

#[test]
fn a_read_nobody_got_leaves_its_once_grant_and_is_read_again() {
    let setup = setup();
    let id = card(&setup, "secret_reveal");
    decide(&setup, &id, true, Some(Scope::Once));
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    assert_eq!(
        reveals(&setup),
        0,
        "nothing is read before a call can have it"
    );
    handing.answer(&stop()).unwrap();
    // Claimed: neither another call nor a worker started now reads by it.
    let mut other = call(&setup, "secret_reveal", Some(&id), &stop());
    assert_eq!(code(other.answer(&stop())), Some(ErrorCode::Expired));
    let grants = std::fs::read_to_string(setup.dir.path().join("secrets/grants.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&grants).unwrap()["grants"],
        json!([])
    );
    handing.back();
    assert_eq!(outcomes(&setup), ["sent"], "this worker may end now");
    handing.answer(&stop()).unwrap();
    handing.taken();
    assert_eq!(
        (reveals(&setup), outcomes(&setup)),
        (2, vec!["sent".into(), "ok".into()])
    );
    let mut late = call(&setup, "secret_reveal", Some(&id), &stop());
    assert_eq!(code(late.answer(&stop())), Some(ErrorCode::Expired));
}

#[test]
fn a_once_grant_revoked_while_its_values_are_on_their_way_does_not_come_back() {
    let setup = setup();
    let id = card(&setup, "secret_reveal");
    let grant = decide(&setup, &id, true, Some(Scope::Once)).unwrap();
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    setup.secrets.revoke(&Who::Owner, &grant).unwrap();
    handing.back();
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    assert_eq!(outcomes(&setup), ["sent", ErrorCode::Expired.as_str()]);
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_read_whose_call_went_is_audited_and_its_agent_told() {
    let setup = setup();
    let id = card(&setup, "secret_reveal");
    decide(&setup, &id, true, Some(Scope::Once));
    let before = told(&setup);
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    handing.missed();
    assert_eq!(told(&setup), before + 1);
    // The provider gave the values, though nobody has them.
    assert_eq!(outcomes(&setup), ["sent", ErrorCode::Failed.as_str()]);
}

/// The owner answers in the moment between a caller's going and its call's noticing.
#[test]
fn an_answer_given_as_its_caller_goes_waits_for_the_next_call_and_its_agent_is_told_once() {
    let setup = setup();
    let id = card(&setup, "secret_ask");
    let went = stop();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let ask = asks::AskValue {
                label: "PIN".into(),
                wait_ms: Some(60_000),
                request: Some(id.clone()),
                ..asks::AskValue::default()
            };
            setup.secrets.ask_value(&agent("c1"), &ask, &went)
        });
        while setup.secrets.requests.get(&id).unwrap().waiting == 0 {
            std::thread::yield_now();
        }
        let before = told(&setup);
        went.store(true, std::sync::atomic::Ordering::Release);
        owner_types(&setup, &id);
        assert_eq!(code(waiting.join().unwrap()), Some(ErrorCode::Pending));
        assert_eq!(told(&setup), before + 1);
    });
    assert!(outcomes(&setup).is_empty(), "nobody has it");
    let mut next = call(&setup, "secret_ask", Some(&id), &stop());
    assert_eq!(next.answer(&stop()).unwrap(), json!({"value": VALUE}));
    // Nor is it told again by a call that came after the answer and went.
    next.back();
    let before = told(&setup);
    let mut late = call(&setup, "secret_ask", Some(&id), &AtomicBool::new(true));
    assert_eq!(code(late.answer(&stop())), Some(ErrorCode::Pending));
    assert_eq!(told(&setup), before);
}

/// A try that may have arrived is made again with nobody else getting the answer between.
#[test]
fn an_answer_sent_again_while_unsure_stays_its_calls_alone() {
    let setup = setup();
    let id = card(&setup, "secret_reveal");
    decide(&setup, &id, true, Some(Scope::Once));
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    handing.answer(&stop()).unwrap();
    let mut other = call(&setup, "secret_reveal", Some(&id), &stop());
    assert_eq!(code(other.answer(&stop())), Some(ErrorCode::Expired));
    handing.unsure();
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
    let id = card(&setup, "secret_ask");
    owner_types(&setup, &id);
    let mut handing = call(&setup, "secret_ask", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    assert_eq!(handing.answer(&stop()).unwrap(), json!({"value": VALUE}));
    handing.unsure();
    let failed = ErrorCode::Failed.as_str();
    assert_eq!(outcomes(&setup), ["sent", failed, "sent", failed]);
}

/// Once a try may have arrived, a refused retry does not say the values never left.
#[test]
fn a_retry_refused_while_unsure_is_audited_as_failed() {
    let setup = setup();
    let failed = ErrorCode::Failed.as_str();
    // Its grant was revoked.
    let id = card(&setup, "secret_reveal");
    let grant = decide(&setup, &id, true, Some(Scope::Once)).unwrap();
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    setup.secrets.revoke(&Who::Owner, &grant).unwrap();
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    handing.taken();
    assert_eq!(outcomes(&setup), ["sent", failed]);
    // Its provider locked.
    let id = card(&setup, "secret_reveal");
    decide(&setup, &id, true, Some(Scope::Once));
    let mut handing = call(&setup, "secret_reveal", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    *setup.state.lock().unwrap() = ProviderState::Locked;
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Locked));
    handing.taken();
    assert_eq!(outcomes(&setup)[2..], ["sent", failed]);
    // Its card dropped the typed value.
    let id = card(&setup, "secret_ask");
    owner_types(&setup, &id);
    let mut handing = call(&setup, "secret_ask", Some(&id), &stop());
    handing.answer(&stop()).unwrap();
    setup
        .secrets
        .upkeep(now_ms() + vendetta_protocol::secrets::ANSWER_KEPT_MS);
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    handing.taken();
    assert_eq!(outcomes(&setup)[4..], ["sent", failed]);
}

#[test]
fn a_retry_reads_nothing_once_any_of_its_grants_is_revoked() {
    const KEY: &str = "test://Agents/Deploy key";
    let setup = setup();
    let me = Who::Agent(agent("c1"));
    let read = |references: &[&str]| {
        let params = json!({"references": references, "wait_ms": 0});
        methods::serve_handing(&setup.secrets, "secret_reveal", params, &me, &stop())
    };
    let allow = |reference: &str, scope: Scope| {
        let said = read(&[reference]).answer(&stop()).unwrap_err().to_string();
        let id = said.rsplit(' ').next().unwrap();
        decide(&setup, id, true, Some(scope)).unwrap()
    };
    allow(PAT, Scope::Once);
    let session = allow(KEY, Scope::Session);
    let mut handing = read(&[PAT, KEY]);
    handing.answer(&stop()).unwrap();
    // Both still stand, this call's own claim among them.
    handing.answer(&stop()).unwrap();
    assert_eq!(reveals(&setup), 4);
    setup.secrets.revoke(&Who::Owner, &session).unwrap();
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    assert_eq!(reveals(&setup), 4, "nothing is read again");
}
