//! Voice calls through the whole plugin and a paired device, against a
//! stand-in worker that relays service calls as the worker does: the app's
//! calls to a scripted provider (`fake-voice`) and brain (`fake-brain`), and
//! theirs to the app's `voice` service. The hub's rules: `voice::hub`'s tests.

use super::plugin::*;
use super::sandbox::*;
use super::*;
use std::collections::HashMap;

const KIND: &str = "fake-websocket";

#[derive(Default)]
struct Services {
    /// What the app called on the provider and the brain: (service, method, args).
    called: Vec<(String, String, Value)>,
    /// Calls to the app's `voice` service, waiting for it to take them.
    waiting: HashMap<u64, Value>,
    replies: HashMap<u64, Value>,
    provider_gone: bool,
}

fn answer(services: &Mutex<Services>, method: &str, params: &Value) -> Option<Reply> {
    let mut services = services.lock().unwrap();
    Some(Reply::Ok(match method {
        "people" => json!({"me": {"name": "georgi", "display_name": "Georgi", "admin": true},
                           "people": []}),
        "services" => {
            let mut listed = vec![json!({"name": "fake-brain", "plugin": "fake-brain"})];
            if !services.provider_gone {
                listed.push(json!({"name": "fake-voice", "plugin": "fake-voice"}));
            }
            json!({ "services": listed })
        }
        "service_call" if params["service"] == "speech" => return None,
        "service_call" => {
            let (service, called) = (
                params["service"].as_str().unwrap(),
                params["method"].as_str().unwrap(),
            );
            if service == "fake-voice" && services.provider_gone {
                return Some(Reply::Err("service_unknown: no service fake-voice".into()));
            }
            services
                .called
                .push((service.into(), called.into(), params["args"].clone()));
            match called {
                "offer" => json!({ "transports": [KIND] }),
                "start" => {
                    json!({"transport": {"kind": KIND, "url": "wss://example.invalid/voice"},
                                  "expires_ms": crate::app_devices::now_ms() + 120_000})
                }
                _ => json!({}),
            }
        }
        "service_take" => services
            .waiting
            .remove(&params["call"].as_u64().unwrap())
            .unwrap_or(Value::Null),
        "service_reply" => {
            services
                .replies
                .insert(params["call"].as_u64().unwrap(), params.clone());
            json!({})
        }
        _ => return None,
    }))
}

struct Call {
    worker: Arc<Worker>,
    services: Arc<Mutex<Services>>,
    next: u64,
}

impl Call {
    /// `plugin` calls the app's `voice` service; its reply.
    fn serve(&mut self, plugin: &str, method: &str, args: Value) -> Value {
        self.next += 1;
        let call = self.next;
        self.services.lock().unwrap().waiting.insert(
            call,
            json!({"call": call, "service": "voice", "method": method, "args": args,
                   "caller": {"kind": "plugin", "plugin": plugin},
                   "deadline_ms": crate::app_devices::now_ms() + 2000}),
        );
        self.worker
            .event(json!({"kind": "service_call", "call": call, "service": "voice"}));
        wait_for("the voice service's reply", || {
            self.services.lock().unwrap().replies.remove(&call)
        })
    }

    /// The args of the app's call of `service`'s `method`, the `count`th.
    fn called(&self, service: &str, method: &str, count: usize) -> Value {
        wait_for(&format!("{service}.{method} x{count}"), || {
            self.services
                .lock()
                .unwrap()
                .called
                .iter()
                .filter(|(s, m, _)| s == service && m == method)
                .nth(count - 1)
                .map(|(_, _, args)| args.clone())
        })
    }
}

fn start(socket: &mut Client, seen: &mut Vec<Value>, request: &str) -> Value {
    write(
        socket,
        json!({"type": "voice_start", "request": request, "transports": ["other-kind", KIND]}),
    );
    let started = socket.until(seen, "voice_started", |f| {
        f["type"] == "voice_started" && f["request"] == request
    });
    assert_eq!(started["ok"], true, "{started}");
    started
}

fn phase(socket: &mut Client, seen: &mut Vec<Value>, session: &Value, phase: &str) -> Value {
    socket.until(seen, phase, |f| {
        f["type"] == "voice" && f["session"] == *session && f["phase"] == phase
    })
}

/// The device is offered calls; a call starts on both sides; the provider
/// goes live and thinking, and its nudge reaches the device, whose answer
/// reaches the provider; the brain is refused the provider's method; focus
/// reaches the brain; `voice_stop`, the provider's end, and a dropped device
/// each end a call on both sides.
#[test]
fn a_voice_call_relays_between_the_device_the_provider_and_the_brain() {
    let services = Arc::new(Mutex::new(Services::default()));
    let served = services.clone();
    let (directory, state) = state();
    let sandbox = Sandbox::default();
    let worker = Worker::serve(state.join("control.sock"), move |method, params| {
        answer(&served, method, params).unwrap_or_else(|| sandbox.answer(method, params))
    });
    let plugin = Plugin::start(
        directory,
        None,
        Some(crate::voice::Calls {
            provider: "fake-voice".into(),
            brain: "fake-brain".into(),
            max_seconds: 600,
        }),
    );
    let mut call = Call {
        worker: worker.clone(),
        services: services.clone(),
        next: 0,
    };
    let (mut socket, token, snapshot) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    if snapshot["features"]["voice_conversation"] != true {
        socket.until(&mut seen, "voice offered", |f| {
            f["type"] == "features" && f["features"]["voice_conversation"] == true
        });
    }

    let started = start(&mut socket, &mut seen, "v1");
    let session = started["session"].clone();
    let id = session.as_str().unwrap().to_owned();
    assert!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        started["transport"],
        json!({"kind": KIND, "url": "wss://example.invalid/voice"})
    );
    assert!(started["expires_ms"].as_i64().unwrap() > crate::app_devices::now_ms());
    assert_eq!(call.called("fake-voice", "start", 1)["call"], json!(id));
    let open = call.called("fake-brain", "open", 1);
    assert_eq!(
        (&open["provider"], &open["conversation_key"]),
        (&json!("fake-voice"), &Value::Null)
    );
    let first = socket.until(&mut seen, "the first voice event", |f| f["type"] == "voice");
    assert_eq!(first["session"], session);
    assert!(
        first.get("topic").is_none() && first.get("agent").is_none(),
        "{first}"
    );

    let refused = call.serve("fake-brain", "live", json!({"call": id}));
    assert!(
        refused["error"].is_string(),
        "the brain went live: {refused}"
    );
    let live = call.serve("fake-voice", "live", json!({"call": id}));
    assert!(live.get("error").is_none(), "{live}");
    phase(&mut socket, &mut seen, &session, "live");
    call.serve("fake-voice", "phase", json!({"call": id, "thinking": true}));
    phase(&mut socket, &mut seen, &session, "thinking");
    call.serve(
        "fake-voice",
        "phase",
        json!({"call": id, "thinking": false}),
    );
    phase(&mut socket, &mut seen, &session, "live");
    let nudge = json!({"kind": "nudge", "nonce": "ab".repeat(16)});
    call.serve("fake-voice", "event", json!({"call": id, "event": nudge}));
    let heard = socket.until(&mut seen, "the nudge", |f| f["type"] == "voice_provider");
    assert_eq!(
        heard,
        json!({"type": "voice_provider", "session": session, "event": nudge})
    );
    let nudged = json!({"kind": "nudged", "nonce": "ab".repeat(16)});
    write(
        &mut socket,
        json!({"type": "voice_provider", "session": session, "event": nudged}),
    );
    assert_eq!(call.called("fake-voice", "client", 1)["event"], nudged);

    write(
        &mut socket,
        json!({"type": "voice_focus", "session": session}),
    );
    phase(&mut socket, &mut seen, &session, "live");
    assert!(call.called("fake-brain", "focus", 1)["conversation_key"].is_null());

    write(
        &mut socket,
        json!({"type": "voice_stop", "session": session}),
    );
    let ended = phase(&mut socket, &mut seen, &session, "ended");
    assert_eq!(ended["reason"], "stopped");
    assert_eq!(call.called("fake-voice", "stop", 1)["reason"], "stopped");
    call.called("fake-brain", "close", 1);

    // The provider plugin goes: its call ends.
    let second = start(&mut socket, &mut seen, "v2")["session"].clone();
    call.serve("fake-voice", "live", json!({"call": second}));
    phase(&mut socket, &mut seen, &second, "live");
    services.lock().unwrap().provider_gone = true;
    worker.emit("services");
    let ended = phase(&mut socket, &mut seen, &second, "ended");
    assert_eq!(ended["reason"], "provider");
    call.called("fake-brain", "close", 2);

    // Back again; a device that drops ends its call.
    services.lock().unwrap().provider_gone = false;
    worker.emit("services");
    let third = start(&mut socket, &mut seen, "v3")["session"].clone();
    call.serve("fake-voice", "live", json!({"call": third}));
    phase(&mut socket, &mut seen, &third, "live");
    drop(socket);
    assert_eq!(call.called("fake-voice", "stop", 2)["reason"], "connection");
    call.called("fake-brain", "close", 3);
    let _ = token;
}
