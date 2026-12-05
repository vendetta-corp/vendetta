use super::*;
use crate::{
    call::tests::{BRAIN, Fake, KEY},
    engine::Minted,
};
use std::sync::Mutex;

struct FakeEngine {
    minted: Mutex<Vec<String>>,
    fail: bool,
}

impl Engine for FakeEngine {
    fn provision(&self, _: &str, _: &AtomicBool) -> Result<()> {
        Ok(())
    }

    fn mint(&self, ws_url: &str, _: &AtomicBool) -> Result<Minted> {
        ensure!(!self.fail, "HTTP 401");
        let mut minted = self.minted.lock().unwrap();
        minted.push(ws_url.to_owned());
        Ok(Minted {
            url: format!("wss://api.example.invalid/c?n={}", minted.len()),
            conversation: format!("conv_{}", minted.len()),
            expires_ms: 1,
            upstream_key: KEY,
        })
    }
}

fn provider_with(public_url: Option<&str>, fail: bool) -> (Provider, Arc<Fake>, Arc<Calls>) {
    let fake = Fake::new();
    let calls = Arc::new(Calls::new());
    let mut text = "token = { env = 'KEY' }\nvoice = 'abc'\n".to_owned();
    if let Some(url) = public_url {
        text.push_str(&format!("public_url = '{url}'\n"));
    }
    let settings = crate::settings::parse(&text).unwrap();
    let engine = Arc::new(FakeEngine {
        minted: Mutex::default(),
        fail,
    });
    (
        Provider::new(&settings, engine, calls.clone(), fake.clone()),
        fake,
        calls,
    )
}

fn start_args(id: &str) -> Value {
    json!({"call": id, "brain": BRAIN, "transports": ["other", KIND], "max_seconds": 600})
}

fn error(result: Result<Value>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn the_hub_is_offered_and_starts_a_call_with_its_signed_url() {
    let (provider, fake, _) = provider_with(Some("wss://h.example:8443/voice"), false);
    assert_eq!(
        error(provider.serve("offer", &json!({}), Some("other"))),
        "refused"
    );
    assert_eq!(error(provider.serve("offer", &json!({}), None)), "refused");
    assert_eq!(
        provider.serve("offer", &json!({}), Some("app")).unwrap(),
        json!({"transports": [KIND]})
    );
    let id = "e".repeat(32);
    assert_eq!(
        error(provider.serve("start", &start_args(&id), Some(BRAIN))),
        "refused"
    );
    let started = provider
        .serve("start", &start_args(&id), Some("app"))
        .unwrap();
    assert_eq!(
        started,
        json!({"transport": {"kind": KIND, "url": "wss://api.example.invalid/c?n=1"}, "expires_ms": 1})
    );
    // The same id again, or past two calls, is refused.
    assert_eq!(
        error(provider.serve("start", &start_args(&id), Some("app"))),
        "invalid"
    );
    let mut bad = start_args(&"f".repeat(32));
    bad["transports"] = json!(["other"]);
    assert_eq!(
        error(provider.serve("start", &bad, Some("app"))),
        "no_transport"
    );
    for (field, value) in [
        ("call", json!("short")),
        ("brain", json!("Not A Name")),
        ("max_seconds", json!(30)),
    ] {
        let mut bad = start_args(&"f".repeat(32));
        bad[field] = value;
        assert_eq!(
            error(provider.serve("start", &bad, Some("app"))),
            "invalid",
            "{field}"
        );
    }
    fake.serving.lock().unwrap().remove(BRAIN);
    assert_eq!(
        error(provider.serve("start", &start_args(&"f".repeat(32)), Some("app"))),
        "no_brain"
    );
}

#[test]
fn without_a_public_address_nothing_is_offered() {
    let (provider, fake, _) = provider_with(None, false);
    assert_eq!(
        provider.serve("offer", &json!({}), Some("app")).unwrap(),
        json!({"transports": []})
    );
    assert_eq!(
        error(provider.serve("start", &start_args(&"a".repeat(32)), Some("app"))),
        "no_public_address"
    );
    // The exposing plugin's address, once it serves one.
    *fake.public.lock().unwrap() = Some("wss://host.example/voice".into());
    assert_eq!(
        provider.serve("offer", &json!({}), Some("app")).unwrap(),
        json!({"transports": [KIND]})
    );
    let (failing, _, _) = provider_with(Some("wss://h.example/voice"), true);
    assert_eq!(
        error(failing.serve("start", &start_args(&"a".repeat(32)), Some("app"))),
        "mint_failed"
    );
}

#[test]
fn each_side_is_heard_only_for_its_own_methods() {
    let (provider, fake, calls) = provider_with(Some("wss://h.example/voice"), false);
    let id = "c".repeat(32);
    provider
        .serve("start", &start_args(&id), Some("app"))
        .unwrap();
    let call = json!({"call": id});
    let say = json!({"call": id, "turn": 1, "text": "Hi", "final": true});
    let client = json!({"call": id, "event": {"kind": "nudged", "nonce": "x"}});
    assert_eq!(error(provider.serve("say", &say, Some("app"))), "refused");
    assert_eq!(
        error(provider.serve("speak", &call, Some("app"))),
        "refused"
    );
    assert_eq!(
        error(provider.serve("client", &client, Some(BRAIN))),
        "refused"
    );
    assert_eq!(error(provider.serve("stop", &call, Some(BRAIN))), "refused");
    assert_eq!(
        error(provider.serve(
            "say",
            &json!({"call": "0".repeat(32), "turn": 1}),
            Some(BRAIN)
        )),
        "unknown_call"
    );
    assert_eq!(
        error(provider.serve("nudge", &call, Some("app"))),
        "unknown_method"
    );
    // No turn is open: the brain's words are stale.
    assert_eq!(
        provider.serve("say", &say, Some(BRAIN)).unwrap(),
        json!({"stale": true})
    );
    assert_eq!(
        provider.serve("client", &client, Some("app")).unwrap(),
        json!({})
    );
    fake.taken();
    assert_eq!(
        provider.serve("speak", &call, Some(BRAIN)).unwrap(),
        json!({})
    );
    assert_eq!(fake.taken()[0].1, "event");
    assert_eq!(
        provider.serve("stop", &call, Some("app")).unwrap(),
        json!({})
    );
    assert!(
        fake.taken().is_empty(),
        "the hub stopped it: it is not told"
    );
    assert!(calls.get(&id).is_err());
    assert_eq!(
        error(provider.serve("speak", &call, Some(BRAIN))),
        "unknown_call"
    );
}
