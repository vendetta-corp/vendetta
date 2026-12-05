use super::*;
use std::collections::{HashMap, HashSet};

const PROVIDER: &str = "voice-elevenlabs";
const BRAIN: &str = "voice-brain";
const KIND: &str = "elevenlabs-websocket";

struct Fake {
    sent: Mutex<Vec<(u64, Value)>>,
    calls: Mutex<Vec<(String, String, Value)>>,
    serving: Mutex<HashMap<String, String>>,
    offer: Mutex<Value>,
    fail: Mutex<HashSet<&'static str>>,
    admin: bool,
}

impl Fake {
    fn new(admin: bool) -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
            calls: Mutex::default(),
            serving: Mutex::new(HashMap::from([
                (PROVIDER.into(), PROVIDER.into()),
                (BRAIN.into(), BRAIN.into()),
            ])),
            offer: Mutex::new(json!({"transports": [KIND]})),
            fail: Mutex::default(),
            admin,
        })
    }

    fn sent(&self) -> Vec<(u64, Value)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    fn calls(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl Ports for Fake {
    fn send(&self, connection: u64, frame: Value) -> bool {
        self.sent.lock().unwrap().push((connection, frame));
        true
    }

    fn call(&self, service: &str, method: &str, args: Value, _: Duration) -> Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push((service.into(), method.into(), args));
        if self
            .fail
            .lock()
            .unwrap()
            .contains(format!("{service}.{method}").as_str())
        {
            bail!("service_gone");
        }
        Ok(match method {
            "offer" => self.offer.lock().unwrap().clone(),
            "start" => json!({"transport": {"kind": KIND, "url": "wss://example.invalid/c"},
                              "expires_ms": now_ms() + 120_000}),
            _ => json!({}),
        })
    }

    fn serving(&self, service: &str) -> Option<String> {
        self.serving.lock().unwrap().get(service).cloned()
    }

    fn admin(&self, _: u64) -> bool {
        self.admin
    }

    fn conversation(&self, topic: Option<&str>) -> Result<Option<String>> {
        match topic {
            None => Ok(None),
            Some("chat-1") => Ok(Some("conv-1".into())),
            Some(_) => bail!("That chat has no agent"),
        }
    }

    fn chat(&self, conversation: Option<&str>) -> Option<String> {
        match conversation {
            None => Some("master-chat".into()),
            Some("conv-1") => Some("chat-1".into()),
            Some(_) => None,
        }
    }

    fn agent(&self, topic: Option<&str>) -> Option<wire::TopicState> {
        Some(match topic {
            Some(_) => wire::TopicState::Running,
            None => wire::TopicState::Idle,
        })
    }

    fn detach(&self, work: Box<dyn FnOnce() + Send>) {
        work();
    }
}

fn hub(fake: &Arc<Fake>) -> Hub {
    Hub::new(
        fake.clone(),
        Some(Calls {
            provider: PROVIDER.into(),
            brain: BRAIN.into(),
            max_seconds: 600,
        }),
    )
}

fn request(id: &str, topic: Option<&str>) -> wire::VoiceCallStart {
    wire::VoiceCallStart {
        request: id.into(),
        topic: topic.map(str::to_owned),
        transports: vec!["elevenlabs-webrtc".into(), KIND.into()],
    }
}

/// Starts a call on `connection` and returns its session.
fn started(hub: &Hub, fake: &Fake, connection: u64, topic: Option<&str>) -> String {
    hub.start(connection, request("r", topic));
    let sent = fake.sent();
    let reply = &sent[0].1;
    assert_eq!(reply["type"], "voice_started", "{sent:?}");
    assert_eq!(reply["ok"], true, "{reply}");
    reply["session"].as_str().unwrap().to_owned()
}

fn methods(calls: &[(String, String, Value)]) -> Vec<String> {
    calls
        .iter()
        .map(|(service, method, _)| format!("{service}.{method}"))
        .collect()
}

#[test]
fn a_call_starts_goes_live_relays_and_stops() {
    let fake = Fake::new(true);
    let hub = hub(&fake);
    hub.start(1, request("r1", Some("chat-1")));
    let calls = fake.calls();
    let mut called = methods(&calls);
    called.sort();
    assert_eq!(
        called,
        [
            "voice-brain.open",
            "voice-elevenlabs.offer",
            "voice-elevenlabs.start"
        ]
    );
    let open = &calls
        .iter()
        .find(|(_, method, _)| method == "open")
        .unwrap()
        .2;
    let start = &calls
        .iter()
        .find(|(_, method, _)| method == "start")
        .unwrap()
        .2;
    let id = open["call"].as_str().unwrap().to_owned();
    assert!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(open["provider"], PROVIDER);
    assert_eq!(open["conversation_key"], "conv-1");
    assert_eq!(start["call"], id.as_str());
    assert_eq!(start["brain"], BRAIN);
    assert_eq!(start["transports"], json!(["elevenlabs-webrtc", KIND]));
    assert_eq!(start["max_seconds"], 600);
    let sent = fake.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].1["type"], "voice_started");
    assert_eq!(sent[0].1["request"], "r1");
    assert_eq!(sent[0].1["session"], id.as_str());
    assert_eq!(sent[0].1["transport"]["kind"], KIND);
    assert!(sent[0].1["expires_ms"].as_i64().unwrap() > now_ms());
    assert_eq!(
        sent[1].1,
        json!({"type": "voice", "session": id, "phase": "connecting", "topic": "chat-1", "agent": "running"})
    );

    let call = json!({"call": id});
    hub.serve("live", &call, Some(PROVIDER)).unwrap();
    hub.serve("live", &call, Some(PROVIDER)).unwrap();
    let sent = fake.sent();
    assert_eq!(sent.len(), 1, "a repeated live shows once");
    assert_eq!(sent[0].1["phase"], "live");
    hub.serve(
        "phase",
        &json!({"call": id, "thinking": true}),
        Some(PROVIDER),
    )
    .unwrap();
    assert_eq!(fake.sent()[0].1["phase"], "thinking");
    hub.serve(
        "phase",
        &json!({"call": id, "thinking": false}),
        Some(PROVIDER),
    )
    .unwrap();
    assert_eq!(fake.sent()[0].1["phase"], "live");

    let nudge = json!({"kind": "nudge", "nonce": "ab".repeat(16)});
    hub.serve(
        "event",
        &json!({"call": id, "event": nudge}),
        Some(PROVIDER),
    )
    .unwrap();
    assert_eq!(
        fake.sent(),
        [(
            1,
            json!({"type": "voice_provider", "session": id, "event": nudge})
        )]
    );
    let nudged = json!({"kind": "nudged", "nonce": "ab".repeat(16)});
    hub.client(1, &id, nudged.as_object().unwrap().clone())
        .unwrap();
    assert_eq!(
        fake.calls(),
        [(
            PROVIDER.into(),
            "client".into(),
            json!({"call": id, "event": nudged})
        )]
    );
    let big = json!({"kind": "x", "pad": "x".repeat(MAX_EVENT)});
    assert!(
        hub.client(1, &id, big.as_object().unwrap().clone())
            .is_err()
    );
    assert!(
        hub.serve("event", &json!({"call": id, "event": big}), Some(PROVIDER))
            .is_err()
    );
    // Another connection's device can't touch it.
    assert!(hub.client(2, &id, Map::new()).is_err());
    assert!(hub.stop(2, &id).is_err());

    // The brain moves the focus to the Master.
    let focused = hub
        .serve(
            "focus",
            &json!({"call": id, "conversation_key": null}),
            Some(BRAIN),
        )
        .unwrap();
    assert_eq!(focused, json!({"topic": "master-chat"}));
    assert_eq!(
        fake.sent()[0].1,
        json!({"type": "voice", "session": id, "phase": "live", "agent": "idle"})
    );
    assert_eq!(
        hub.serve(
            "focus",
            &json!({"call": id, "conversation_key": "conv-9"}),
            Some(BRAIN)
        )
        .unwrap_err()
        .to_string(),
        "no_chat"
    );
    // The device moves it back: the brain hears first.
    hub.focus(1, &id, Some("chat-1".into())).unwrap();
    assert_eq!(
        fake.calls(),
        [(
            BRAIN.into(),
            "focus".into(),
            json!({"call": id, "conversation_key": "conv-1"})
        )]
    );
    assert_eq!(fake.sent()[0].1["topic"], "chat-1");
    assert!(hub.focus(1, &id, Some("chat-2".into())).is_err());

    hub.stop(1, &id).unwrap();
    assert_eq!(
        fake.sent(),
        [(
            1,
            json!({"type": "voice", "session": id, "phase": "ended", "topic": "chat-1",
                   "agent": "running", "reason": "stopped"})
        )]
    );
    let mut called = methods(&fake.calls());
    called.sort();
    assert_eq!(called, ["voice-brain.close", "voice-elevenlabs.stop"]);
    assert_eq!(
        hub.serve("live", &call, Some(PROVIDER))
            .unwrap_err()
            .to_string(),
        "unknown_call"
    );
}

#[test]
fn only_the_calls_own_provider_and_brain_are_heard() {
    let fake = Fake::new(true);
    let hub = hub(&fake);
    let id = started(&hub, &fake, 1, None);
    fake.calls();
    let call = json!({"call": id});
    let refused = |method: &str, args: &Value, caller: Option<&str>| {
        hub.serve(method, args, caller).unwrap_err().to_string()
    };
    assert_eq!(refused("live", &call, Some("other")), "refused");
    assert_eq!(refused("live", &call, None), "refused");
    assert_eq!(refused("live", &call, Some(BRAIN)), "refused");
    assert_eq!(refused("phase", &call, Some(BRAIN)), "refused");
    assert_eq!(refused("event", &call, Some(BRAIN)), "refused");
    assert_eq!(
        refused(
            "focus",
            &json!({"call": id, "conversation_key": null}),
            Some(PROVIDER)
        ),
        "refused"
    );
    assert_eq!(
        refused("live", &json!({"call": "0".repeat(32)}), Some(PROVIDER)),
        "unknown_call"
    );
    assert_eq!(refused("live", &json!({}), Some(PROVIDER)), "unknown_call");
    assert_eq!(refused("speak", &call, Some(PROVIDER)), "unknown_method");
    assert_eq!(
        refused(
            "ended",
            &json!({"call": id, "reason": "bored"}),
            Some(BRAIN)
        ),
        "invalid"
    );
    assert!(fake.sent().is_empty() && fake.calls().is_empty());

    // The brain hangs up: the provider stops, the brain is not called back.
    hub.serve(
        "ended",
        &json!({"call": id, "reason": "hangup"}),
        Some(BRAIN),
    )
    .unwrap();
    assert_eq!(fake.sent()[0].1["reason"], "hangup");
    assert_eq!(methods(&fake.calls()), ["voice-elevenlabs.stop"]);
    let id = started(&hub, &fake, 1, None);
    fake.calls();
    hub.serve(
        "ended",
        &json!({"call": id, "reason": "upstream"}),
        Some(PROVIDER),
    )
    .unwrap();
    assert_eq!(fake.sent()[0].1["reason"], "provider");
    assert_eq!(methods(&fake.calls()), ["voice-brain.close"]);
}

#[test]
fn a_new_call_replaces_the_owners_last() {
    let fake = Fake::new(true);
    let hub = hub(&fake);
    let first = started(&hub, &fake, 1, None);
    fake.calls();
    hub.start(2, request("r2", Some("chat-1")));
    let sent = fake.sent();
    assert_eq!(sent[0].0, 1);
    assert_eq!(sent[0].1["session"], first.as_str());
    assert_eq!(sent[0].1["reason"], "replaced");
    assert_eq!(sent[1].0, 2);
    assert_eq!(sent[1].1["ok"], true);
    let second = sent[1].1["session"].as_str().unwrap();
    assert_ne!(second, first);
    let stops: Vec<_> = fake
        .calls()
        .into_iter()
        .filter(|(_, method, _)| method == "stop" || method == "close")
        .collect();
    assert_eq!(stops.len(), 2);
    assert!(
        stops
            .iter()
            .all(|(_, _, args)| args["call"] == first.as_str())
    );
    assert!(
        stops
            .iter()
            .any(|(_, _, args)| args["reason"] == "replaced")
    );
    // The old call is gone.
    assert!(hub.stop(1, &first).is_err());
    assert!(
        hub.serve("live", &json!({"call": first}), Some(PROVIDER))
            .is_err()
    );
}

#[test]
fn a_call_ends_when_a_service_goes_or_the_device_drops() {
    let fake = Fake::new(true);
    let hub = hub(&fake);
    let id = started(&hub, &fake, 1, None);
    fake.calls();
    hub.services_changed();
    assert!(fake.sent().is_empty(), "both still serve");
    fake.serving.lock().unwrap().remove(BRAIN);
    hub.services_changed();
    assert_eq!(fake.sent()[0].1["reason"], "brain");
    assert_eq!(methods(&fake.calls()), ["voice-elevenlabs.stop"]);
    fake.serving
        .lock()
        .unwrap()
        .insert(BRAIN.into(), BRAIN.into());

    // Another plugin taking the provider's name is not the call's provider.
    let id2 = started(&hub, &fake, 1, None);
    assert_ne!(id, id2);
    fake.calls();
    fake.serving
        .lock()
        .unwrap()
        .insert(PROVIDER.into(), "impostor".into());
    hub.services_changed();
    assert_eq!(fake.sent()[0].1["reason"], "provider");
    assert_eq!(methods(&fake.calls()), ["voice-brain.close"]);
    fake.serving
        .lock()
        .unwrap()
        .insert(PROVIDER.into(), PROVIDER.into());

    let id3 = started(&hub, &fake, 3, None);
    fake.calls();
    hub.closed(4);
    assert!(fake.sent().is_empty() && fake.calls().is_empty());
    hub.closed(3);
    assert_eq!(fake.sent()[0].1["reason"], "connection");
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|(_, _, args)| args["call"] == id3.as_str())
    );
}

#[test]
fn a_call_ends_at_its_limit_or_when_never_connected() {
    let fake = Fake::new(true);
    let hub = hub(&fake);
    started(&hub, &fake, 1, None);
    hub.tick(Instant::now());
    assert!(fake.sent().is_empty());
    hub.tick(Instant::now() + MAX_EXPIRY.min(Duration::from_secs(120)) + CONNECT_GRACE);
    assert_eq!(fake.sent()[0].1["reason"], "connection");

    let id = started(&hub, &fake, 1, None);
    hub.serve("live", &json!({"call": id}), Some(PROVIDER))
        .unwrap();
    fake.sent();
    hub.tick(Instant::now() + Duration::from_secs(300));
    assert!(fake.sent().is_empty(), "a live call stays");
    hub.tick(Instant::now() + Duration::from_secs(600));
    assert_eq!(fake.sent()[0].1["reason"], "limit");
}

#[test]
fn a_start_is_refused_with_why() {
    let refusal = |fake: &Arc<Fake>, hub: &Hub, topic: Option<&str>| {
        hub.start(1, request("r", topic));
        let sent = fake.sent();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].1["ok"], false);
        sent[0].1["message"].as_str().unwrap().to_owned()
    };
    let fake = Fake::new(false);
    assert_eq!(
        refusal(&fake, &hub(&fake), None),
        "Only the admin's devices can call"
    );
    let unset = Hub::new(fake.clone(), None);
    assert!(!unset.configured());
    assert_eq!(refusal(&fake, &unset, None), "Voice calls aren't set up");

    let fake = Fake::new(true);
    let hub = hub(&fake);
    assert_eq!(
        refusal(&fake, &hub, Some("chat-2")),
        "That chat has no agent"
    );
    *fake.offer.lock().unwrap() = json!({"transports": []});
    assert_eq!(refusal(&fake, &hub, None), "No public address for voice");
    *fake.offer.lock().unwrap() = json!({"transports": ["other-kind"]});
    assert_eq!(
        refusal(&fake, &hub, None),
        "This app can't reach the voice provider"
    );
    *fake.offer.lock().unwrap() = json!({"transports": [KIND]});
    fake.serving.lock().unwrap().remove(BRAIN);
    assert_eq!(
        refusal(&fake, &hub, None),
        "The voice provider or brain isn't running"
    );
    fake.serving
        .lock()
        .unwrap()
        .insert(BRAIN.into(), BRAIN.into());
    fake.calls();

    // A side that fails to start: the other is stopped, nothing is left.
    fake.fail.lock().unwrap().insert("voice-brain.open");
    assert_eq!(
        refusal(&fake, &hub, None),
        "The voice brain could not start"
    );
    let calls = fake.calls();
    let id = calls[1].2["call"].clone();
    let ends: Vec<_> = calls
        .iter()
        .filter(|(_, method, args)| (method == "stop" || method == "close") && args["call"] == id)
        .collect();
    assert_eq!(ends.len(), 2, "{calls:?}");
    assert!(
        hub.serve("live", &json!({"call": id}), Some(PROVIDER))
            .is_err()
    );
    fake.fail.lock().unwrap().clear();
    fake.fail.lock().unwrap().insert("voice-elevenlabs.start");
    assert_eq!(
        refusal(&fake, &hub, None),
        "The voice provider could not start"
    );
}
