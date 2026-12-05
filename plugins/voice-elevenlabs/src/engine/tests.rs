use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    sync::Arc,
};

/// What the stand-in holds and saw.
#[derive(Default)]
struct State {
    /// `(id, body)`, oldest first.
    engines: Vec<(String, Value)>,
    /// `(method, path with query, body)`.
    seen: Vec<(String, String, Value)>,
    made: u32,
}

fn query<'a>(target: &'a str, name: &str) -> Option<&'a str> {
    target
        .split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn answer(state: &Mutex<State>, method: &str, target: &str, body: Value) -> (u16, Value) {
    let mut state = state.lock().unwrap();
    state
        .seen
        .push((method.into(), target.into(), body.clone()));
    let path = target.split('?').next().unwrap();
    let known = |state: &State, id: &str| state.engines.iter().any(|(known, _)| known == id);
    match (method, path) {
        ("GET", "/v1/speech-engine") => {
            // Two a page, so finding one walks the cursor.
            let search = query(target, "search").unwrap_or_default();
            let named: Vec<_> = state
                .engines
                .iter()
                .filter(|(_, body)| body["name"].as_str().unwrap().contains(search))
                .collect();
            let from: usize = query(target, "cursor").map_or(0, |c| c.parse().unwrap());
            let page: Vec<_> = named
                .iter()
                .skip(from)
                .take(2)
                .map(|(id, body)| json!({"speech_engine_id": id, "name": body["name"]}))
                .collect();
            let more = from + 2 < named.len();
            (
                200,
                json!({"speech_engines": page, "has_more": more,
                    "next_cursor": more.then(|| (from + 2).to_string())}),
            )
        }
        ("POST", "/v1/speech-engine") => {
            state.made += 1;
            let id = format!("seng_{}", state.made);
            state.engines.push((id.clone(), body.clone()));
            let mut created = body;
            created["speech_engine_id"] = json!(id);
            (201, created)
        }
        ("PATCH", path) if path.starts_with("/v1/speech-engine/") => {
            let id = &path["/v1/speech-engine/".len()..];
            match state.engines.iter_mut().find(|(known, _)| known == id) {
                Some((_, held)) => {
                    *held = body.clone();
                    (200, json!({"speech_engine_id": id}))
                }
                None => (404, json!({})),
            }
        }
        ("GET", "/v1/convai/conversation/get-signed-url") => {
            let agent = query(target, "agent_id").unwrap();
            if !known(&state, agent) {
                return (404, json!({}));
            }
            assert_eq!(query(target, "include_conversation_id"), Some("true"));
            (
                200,
                json!({"signed_url": format!(
                    "wss://api.elevenlabs.io/v1/convai/conversation?agent_id={agent}&conversation_signature=sig"),
                    "conversation_id": "conv_ws1"}),
            )
        }
        ("GET", "/v1/convai/conversation/token") => {
            let agent = query(target, "agent_id").unwrap();
            if !known(&state, agent) {
                return (404, json!({}));
            }
            (
                200,
                json!({"token": "tok-1", "conversation_id": "conv_rtc1"}),
            )
        }
        _ => (400, json!({})),
    }
}

/// A loopback stand-in for ElevenLabs' REST API: engines kept in memory,
/// signed URLs and tokens for those it has, the key checked.
fn stand_in() -> (String, Arc<Mutex<State>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(Mutex::new(State::default()));
    let held = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let (mut length, mut key) = (0, String::new());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if lower.starts_with("xi-api-key:") {
                    key = line[11..].trim().to_owned();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mut parts = request.split_whitespace();
            let (method, target) = (parts.next().unwrap(), parts.next().unwrap());
            let (status, answer) = if key == "secret-key" {
                answer(&held, method, target, body)
            } else {
                (401, json!({"detail": format!("invalid key {key}")}))
            };
            let answer = answer.to_string();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
        }
    });
    (format!("http://{address}"), state)
}

fn settings(endpoint: &str, key: &str) -> Settings {
    crate::settings::parse(&format!(
        "token = {{ command = ['/bin/sh', '-c', 'printf {key}'] }}\n\
         voice = 'JBFqnCBsd6RMkjVDRZzb'\neagerness = 'eager'\nendpoint = '{endpoint}'\n"
    ))
    .unwrap()
}

fn engine_named(name: &str) -> Value {
    json!({"name": name})
}

const URL: &str = "wss://host.tailnet.ts.net:8443/voice";

#[test]
fn upstream_key_is_the_sha256_of_the_base_key() {
    let abc = upstream_key("abc");
    let hex: String = abc.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(upstream_key(" abc\n"), abc);
    assert_eq!(upstream_key("abc_residency_eu"), abc);
    assert_ne!(upstream_key("abc_residency_EU"), abc);
    assert_ne!(upstream_key("abc_residency_"), abc);
}

#[test]
fn the_engine_keeps_privacy_and_calls_the_public_url() {
    let engine = engine(&settings("http://127.0.0.1:9", "k"), URL);
    assert_eq!(engine["name"], "Vendetta");
    assert_eq!(
        engine["speech_engine"],
        json!({"ws_url": URL, "request_headers": {}})
    );
    assert_eq!(engine["turn"]["turn_eagerness"], "eager");
    assert_eq!(engine["conversation"]["max_duration_seconds"], 7200);
    let events = engine["conversation"]["client_events"].to_string();
    assert!(events.contains("\"vad_score\"") && events.contains("\"agent_response_correction\""));
    assert_eq!(engine["auth"]["enable_auth"], true);
    assert_eq!(engine["cascade_timeout_seconds"], 15);
    assert_eq!(
        engine["privacy"],
        json!({"record_voice": false, "retention_days": 0,
            "delete_transcript_and_pii": true, "delete_audio": true})
    );
}

#[test]
fn the_engine_is_created_once_then_kept_to_the_settings_and_url() {
    let (endpoint, state) = stand_in();
    {
        let mut state = state.lock().unwrap();
        for name in ["Vendetta test", "Other", "Vendetta 2"] {
            state.made += 1;
            let id = format!("seng_{}", state.made);
            state.engines.push((id, engine_named(name)));
        }
    }
    let stop = AtomicBool::new(false);
    let first = ElevenLabs::new(&settings(&endpoint, "secret-key")).unwrap();
    first.provision(URL, &stop).unwrap();
    let created = {
        let state = state.lock().unwrap();
        assert_eq!(state.engines.len(), 4, "one created");
        let (id, body) = state.engines.last().unwrap();
        assert_eq!(body, &engine(&settings(&endpoint, "k"), URL));
        id.clone()
    };
    // A later start finds it past the first page and updates it in place.
    let mut changed = settings(&endpoint, "secret-key");
    changed.voice = "Another1".into();
    let second = ElevenLabs::new(&changed).unwrap();
    second.provision(URL, &stop).unwrap();
    {
        let state = state.lock().unwrap();
        assert_eq!(state.engines.len(), 4, "none created");
        assert_eq!(state.engines[3].0, created);
        assert_eq!(state.engines[3].1["tts"]["voice_id"], "Another1");
        let (method, target, _) = state.seen.last().unwrap();
        assert_eq!(
            (method.as_str(), target.as_str()),
            ("PATCH", &*format!("/v1/speech-engine/{created}"))
        );
        assert!(
            state
                .seen
                .iter()
                .any(|(_, target, _)| query(target, "cursor") == Some("2"))
        );
    }
    // A new public URL is kept too, before the next mint.
    second.mint("wss://other.example/voice", &stop).unwrap();
    let state = state.lock().unwrap();
    assert_eq!(
        state.engines[3].1["speech_engine"]["ws_url"],
        "wss://other.example/voice"
    );
}

#[test]
fn each_mint_is_its_own_conversation_with_the_upstream_key() {
    let (endpoint, state) = stand_in();
    let stop = AtomicBool::new(false);
    let engine = ElevenLabs::new(&settings(&endpoint, "secret-key")).unwrap();
    let before = now_ms();
    let minted = engine.mint(URL, &stop).unwrap();
    assert!(minted.url.starts_with("wss://"));
    assert_eq!(minted.conversation, "conv_ws1");
    assert_eq!(minted.upstream_key, upstream_key("secret-key"));
    assert!((before + 110_000..=now_ms() + 120_000).contains(&minted.expires_ms));
    engine.mint(URL, &stop).unwrap();
    // Provisioned once, then the engine is remembered.
    let state = state.lock().unwrap();
    let made = state
        .seen
        .iter()
        .filter(|(method, ..)| method == "POST")
        .count();
    let listed = state
        .seen
        .iter()
        .filter(|(_, target, _)| target.starts_with("/v1/speech-engine?"))
        .count();
    assert_eq!((made, listed), (1, 1));
}

#[test]
fn a_deleted_engine_is_made_again_once() {
    let (endpoint, state) = stand_in();
    let stop = AtomicBool::new(false);
    let engine = ElevenLabs::new(&settings(&endpoint, "secret-key")).unwrap();
    engine.provision(URL, &stop).unwrap();
    state.lock().unwrap().engines.clear();
    assert_eq!(engine.mint(URL, &stop).unwrap().conversation, "conv_ws1");
    let state = state.lock().unwrap();
    assert_eq!(state.engines.len(), 1);
    assert_eq!(state.engines[0].0, "seng_2");
}

#[test]
fn refusals_report_status_without_the_key() {
    let (endpoint, _) = stand_in();
    let stop = AtomicBool::new(false);
    let engine = ElevenLabs::new(&settings(&endpoint, "wrong-key")).unwrap();
    let error = format!("{:#}", engine.mint(URL, &stop).err().unwrap());
    assert!(
        error.contains("401") && !error.contains("wrong-key"),
        "{error}"
    );
    stop.store(true, Ordering::Release);
    assert!(engine.provision(URL, &stop).is_err());
}

#[test]
fn a_refusal_says_why_in_elevenlabs_words() {
    let said = |detail: Value| refusal(&json!({ "detail": detail }), "sk_key");
    assert_eq!(
        said(json!({"status": "invalid_value", "message": "Too long."})).as_deref(),
        Some("invalid_value: Too long.")
    );
    assert_eq!(
        said(json!([{"loc": ["body", "conversation", "max_duration_seconds"], "msg": "at most 3600"}]))
            .as_deref(),
        Some("body.conversation.max_duration_seconds at most 3600")
    );
    assert_eq!(said(json!("two\nlines")).as_deref(), Some("two lines"));
    assert_eq!(said(json!("bad key sk_key")), None);
    assert_eq!(said(json!(3)), None);
    assert_eq!(said(json!("x".repeat(400))).unwrap().len(), 300);
}

#[test]
fn a_signed_url_names_its_conversation() {
    assert_eq!(
        conversation_in(
            "wss://h/c?agent_id=seng_1&conversation_id=conv_9&conversation_signature=s"
        ),
        Some("conv_9")
    );
    assert_eq!(conversation_in("wss://h/c?agent_id=seng_1"), None);
    assert!(!conversation_id("conv 1") && !conversation_id("") && conversation_id("conv_1-a"));
}
