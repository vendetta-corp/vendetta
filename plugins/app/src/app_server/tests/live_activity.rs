//! Live Activities from the whole plugin to a stand-in APNs on loopback,
//! against the sandbox stand-in worker with its Live Activities, overview,
//! and usage. The timing of each push (gaps, usage bands, rotation) is
//! `live_activity`'s own tests'.

use super::plugin::*;
use super::sandbox::*;
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read as _, Write as _};

const BUNDLE: &str = "dev.example.vendetta";

fn hex(pair: &str) -> String {
    pair.repeat(32)
}

/// The worker's Live Activities, its team of muted members beside the
/// sandbox agent, and each provider's limits.
struct Live {
    activities: Vec<Value>,
    /// (name, state, updated_ms, muted)
    team: Vec<(String, &'static str, i64, bool)>,
}

const HOUR: i64 = 3_600_000;

fn limits(now: i64) -> Value {
    json!([
        {"name": "5-hour", "scope": null, "used_percent": 38.4, "window_minutes": 300,
         "resets_at_ms": now + 5 * HOUR},
        {"name": "Weekly", "scope": null, "used_percent": 21.0, "window_minutes": 10_080,
         "resets_at_ms": now + 100 * HOUR},
    ])
}

fn member(name: &str, state: &str, updated_ms: i64, muted: bool) -> Value {
    json!({"id": format!("live-{name}"), "title": name, "provider": "claude", "project": "team",
           "state": state, "detail": "", "updated_ms": updated_ms,
           "conversation_key": format!("conversation-{name}"), "muted": muted})
}

fn overview(sandbox: &Sandbox, live: &Live) -> Value {
    let mut own = sandbox.agent();
    own["muted"] = json!(false);
    let mut agents = vec![own];
    agents.extend(
        live.team
            .iter()
            .map(|(name, state, at, muted)| member(name, state, *at, *muted)),
    );
    let lane = |states: &[&str], newest_first: bool| {
        let mut lane: Vec<Value> = agents
            .iter()
            .filter(|a| states.contains(&a["state"].as_str().unwrap()))
            .cloned()
            .collect();
        lane.sort_by_key(|a| {
            let at = a["updated_ms"].as_i64().unwrap();
            if newest_first { -at } else { at }
        });
        lane
    };
    json!({"attention": lane(&["question", "approval"], false),
           "running": lane(&["running", "starting"], true),
           "ready": lane(&["idle", "unknown"], true), "ended": []})
}

/// A request as APNs got it: its path, headers, and body.
type Pushed = (String, HashMap<String, String>, Value);

/// APNs on loopback: keeps each request and answers 200, or a token's status.
struct Apns {
    origin: String,
    requests: Arc<Mutex<Vec<Pushed>>>,
    statuses: Arc<Mutex<HashMap<String, u16>>>,
}

impl Apns {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let statuses: Arc<Mutex<HashMap<String, u16>>> = Arc::default();
        let (kept, answers) = (requests.clone(), statuses.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let (kept, answers) = (kept.clone(), answers.clone());
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split_whitespace().nth(1).unwrap().to_owned();
                    let mut headers = HashMap::new();
                    loop {
                        let mut header = String::new();
                        reader.read_line(&mut header).unwrap();
                        let header = header.trim_end();
                        if header.is_empty() {
                            break;
                        }
                        let (name, value) = header.split_once(':').unwrap();
                        headers.insert(name.to_lowercase(), value.trim().to_owned());
                    }
                    if headers.get("expect").is_some_and(|e| e == "100-continue") {
                        writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
                    }
                    let length: usize = headers["content-length"].parse().unwrap();
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let token = path.rsplit('/').next().unwrap().to_owned();
                    kept.lock().unwrap().push((
                        path,
                        headers,
                        serde_json::from_slice(&body).unwrap(),
                    ));
                    let status = answers.lock().unwrap().get(&token).copied().unwrap_or(200);
                    let reply = if status == 200 {
                        String::new()
                    } else {
                        json!({"reason": "BadDeviceToken"}).to_string()
                    };
                    write!(
                        writer,
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                });
            }
        });
        Self {
            origin,
            requests,
            statuses,
        }
    }

    fn live(&self) -> Vec<Pushed> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, headers, _)| {
                headers.get("apns-push-type").map(String::as_str) == Some("liveactivity")
            })
            .cloned()
            .collect()
    }

    /// The Live Activity push after the first `seen`.
    fn next(&self, seen: usize, what: &str) -> Pushed {
        wait_for(&format!("no Live Activity push: {what}"), || {
            self.live().get(seen).cloned()
        })
    }
}

fn settings(apns: &Apns, directory: &std::path::Path) -> crate::apns::ApnsSettings {
    use ring::{rand::SystemRandom, signature::*};
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .unwrap();
    let key = directory.join("apns-key.pem");
    std::fs::write(
        &key,
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(pkcs8.as_ref())
        ),
    )
    .unwrap();
    crate::apns::ApnsSettings {
        team_id: "TEAM123456".into(),
        key_id: "KEY1234567".into(),
        topics: vec![BUNDLE.into()],
        key: vendetta_credentials::TokenSource::Command {
            command: vec!["/bin/cat".into(), key.display().to_string()],
        },
        preview: true,
        stand_in: Some(apns.origin.clone()),
    }
}

struct Setup {
    plugin: Plugin,
    worker: Arc<Worker>,
    live: Arc<Mutex<Live>>,
    apns: Apns,
    socket: Client,
    seen: Vec<Value>,
    chat: String,
    /// The status activity's start push.
    status: Value,
}

/// The plugin with APNs on a stand-in, a device paired that reports its
/// push-to-start token, and the status activity's start.
fn setup() -> Setup {
    // SAFETY: set before this test starts any thread; nextest runs each
    // test in a process of its own.
    unsafe {
        std::env::set_var("VENDETTA_TEST_LIVE_TICK_MS", "50");
        std::env::set_var("VENDETTA_TEST_OVERVIEW_GAP_MS", "100");
    }
    let sandbox = Arc::new(Mutex::new(Sandbox::default()));
    let live = Arc::new(Mutex::new(Live {
        activities: Vec::new(),
        team: Vec::new(),
    }));
    let apns = Apns::start();
    let keys = tempfile::tempdir().unwrap();
    let apns_settings = settings(&apns, keys.path());
    let now = crate::app_devices::now_ms();
    let shown = live.clone();
    let (plugin, worker) = sandbox_plugin(
        sandbox,
        move |sandbox, method, params| {
            let live = shown.lock().unwrap();
            Some(match method {
                "live" => Reply::Ok(json!({ "activities": live.activities })),
                "overview" => Reply::Ok(overview(sandbox, &live)),
                "agent_info" => Reply::Ok(json!({"provider": "claude", "supported": true,
                    "limits": limits(now), "conversation_key": params["conversation_key"],
                    "id": null})),
                "project_colors" => Reply::Ok(json!({"colors": [{"project": "team", "color": 5}]})),
                _ => return None,
            })
        },
        Some(apns_settings),
    );
    // The key file is read once, by the signer's loader, before it goes.
    let _keys = keys;
    let (mut socket, _, snapshot) = pair(&plugin.fixture);
    assert_eq!(snapshot["features"]["live_activities"], true, "{snapshot}");
    let mut seen = Vec::new();
    let chat = topic(&mut socket, &snapshot, &mut seen, "the chat", |t| {
        t["title"] == "Shopping"
    })["id"]
        .as_str()
        .unwrap()
        .to_owned();
    write(
        &mut socket,
        json!({"type": "push_token", "token": hex("ab"), "sandbox": true, "bundle": BUNDLE}),
    );
    socket.until(&mut seen, "push_registered", |f| {
        f["type"] == "push_registered"
    });
    write(
        &mut socket,
        json!({"type": "live", "start": hex("cd"), "activities": [],
               "info": {"os": "26.1", "enabled": true, "start_token_seen": true}}),
    );
    let registered = socket.until(&mut seen, "live_registered", |f| {
        f["type"] == "live_registered"
    });
    assert_eq!(
        registered,
        json!({"type": "live_registered", "start": true, "activities": 0, "status": true})
    );
    let (path, headers, status) = apns.next(0, "the status start");
    assert_eq!(path, format!("/3/device/{}", hex("cd")));
    assert_eq!(
        headers["apns-topic"],
        format!("{BUNDLE}.push-type.liveactivity")
    );
    assert_eq!(headers["apns-priority"], "10");
    assert!(headers["authorization"].starts_with("bearer "));
    Setup {
        plugin,
        worker,
        live,
        apns,
        socket,
        seen,
        chat,
        status,
    }
}

impl Setup {
    fn report(&mut self, activities: Value, status: Option<bool>) {
        let mut frame = json!({"type": "live", "start": hex("cd"), "activities": activities});
        if let Some(status) = status {
            frame["status"] = json!(status);
        }
        write(&mut self.socket, frame);
        self.socket.until(&mut self.seen, "live_registered", |f| {
            f["type"] == "live_registered"
        });
    }

    fn status_key(&self) -> String {
        self.status["aps"]["attributes"]["key"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// Always on: the status activity push-starts with nothing happening,
/// "All quiet", carrying usage as the apps' strip shows the chat's `agents info`.
#[test]
fn the_status_activity_starts_at_once_with_usage_as_the_apps_show_it() {
    let mut setup = setup();
    let aps = setup.status["aps"].clone();
    assert_eq!(aps["event"], "start");
    assert_eq!(aps["attributes-type"], "VendettaActivity");
    assert_eq!(aps["attributes"]["kind"], "status");
    assert_eq!(aps["input-push-token"], 1);
    let state = &aps["content-state"];
    assert_eq!(state["title"], "All quiet");
    assert_eq!(state["summary"], json!({"needs": 0, "working": 0}));
    assert!(state.get("projects").is_none(), "{aps}");
    assert!(aps["alert"].get("sound").is_none(), "{aps}");
    assert!(aps["stale-date"].as_i64().unwrap() > crate::app_devices::now_ms() / 1000);
    let chat = setup.chat.clone();
    write(
        &mut setup.socket,
        json!({"type": "agents", "request": "usage-1", "action": "info", "args": {"topic": chat}}),
    );
    let info = setup.socket.until(&mut setup.seen, "agent info", |f| {
        f["type"] == "agents_result" && f["request"] == "usage-1"
    });
    assert_eq!(info["ok"], true, "{info}");
    let limits = &info["value"]["limits"];
    assert_eq!(
        state["usage"],
        json!([
            {"name": "Claude", "left": 79, "window": "wk", "resets": limits[1]["resets_at_ms"]},
            {"name": "Claude", "left": 62, "window": "5h", "resets": limits[0]["resets_at_ms"]},
        ])
    );
}

/// An agent's own activity push-starts with its chat named, and ends with
/// its dismissal on its own token.
#[test]
fn an_agents_activity_starts_with_its_chat_and_ends_with_its_dismissal() {
    let mut setup = setup();
    let status_key = setup.status_key();
    setup.report(json!([{"key": status_key, "token": hex("ef")}]), None);
    let now = crate::app_devices::now_ms();
    let conversation = conversation_key();
    let coach = json!({"id": "agent:coach", "conversation_key": conversation,
        "content": {"title": "Squats", "subtitle": "Set 3 of 5",
                    "progress": {"value": 3, "total": 5}, "timer": {"ends": now + 90_000}},
        "started_ms": now, "updated_ms": now, "state": "active",
        "origin": {"kind": "agent", "name": "Coach", "conversation_key": conversation}});
    let seen = setup.apns.live().len();
    setup.live.lock().unwrap().activities = vec![coach.clone()];
    setup.worker.emit("live");
    let (path, _, body) = setup.apns.next(seen, "the coach start");
    let aps = &body["aps"];
    assert_eq!(path, format!("/3/device/{}", hex("cd")));
    assert_eq!(aps["event"], "start");
    assert_eq!(aps["attributes"]["kind"], "agent");
    let coach_key = aps["attributes"]["key"].as_str().unwrap().to_owned();
    assert!(coach_key.starts_with("agent:coach@"), "{aps}");
    assert_eq!(aps["content-state"]["title"], "Squats");
    assert_eq!(aps["content-state"]["topic"], json!(setup.chat));
    assert_eq!(aps["content-state"]["source"], "Shopping");
    assert_eq!(aps["relevance-score"], 100);
    setup.report(
        json!([{"key": status_key, "token": hex("ef")}, {"key": coach_key, "token": hex("12")}]),
        None,
    );

    let seen = setup.apns.live().len();
    let ended_ms = crate::app_devices::now_ms();
    let mut ended = coach;
    ended["state"] = json!("ended");
    ended["ended_ms"] = json!(ended_ms);
    ended["dismiss_ms"] = json!(ended_ms + 300_000);
    setup.live.lock().unwrap().activities = vec![ended];
    setup.worker.emit("live");
    let (path, _, body) = setup.apns.next(seen, "the coach end");
    assert_eq!(path, format!("/3/device/{}", hex("12")));
    assert_eq!(body["aps"]["event"], "end");
    assert_eq!(body["aps"]["dismissal-date"], (ended_ms + 300_000) / 1000);
}

/// A muted member's question updates the status at once, at priority 10,
/// with the Overview's counts and a row per busy project; a token APNs
/// disowns is dropped and the status activity starts again.
#[test]
fn a_question_updates_the_status_at_once_and_a_disowned_token_starts_it_again() {
    let mut setup = setup();
    let status_key = setup.status_key();
    setup.report(json!([{"key": status_key, "token": hex("ef")}]), None);
    setup.apns.statuses.lock().unwrap().insert(hex("ef"), 410);
    let base = crate::app_devices::now_ms();
    let seen = setup.apns.live().len();
    {
        let mut live = setup.live.lock().unwrap();
        live.team = (1..30)
            .map(|n| (format!("member {n}"), "idle", base - 100_000 - n, n <= 21))
            .collect();
        live.team.extend([
            ("member a".into(), "running", base - 3_000, true),
            ("member b".into(), "question", base, true),
            ("member c".into(), "running", base - 1_000, true),
        ]);
    }
    setup.worker.emit("agents");
    let (path, headers, body) = setup.apns.next(seen, "the asking status");
    assert_eq!(path, format!("/3/device/{}", hex("ef")));
    assert_eq!(headers["apns-priority"], "10");
    let state = &body["aps"]["content-state"];
    assert_eq!(body["aps"]["event"], "update");
    assert_eq!(state["summary"], json!({"needs": 1, "working": 2}));
    assert_eq!(
        state["projects"],
        json!([{"name": "team", "color": 5, "needs": 1, "working": 2}])
    );
    assert_eq!(state["subtitle"], "Question waiting");

    let store = crate::app_devices::store_for(&setup.plugin.fixture.directory);
    wait_for("the disowned activity stayed", || {
        let devices = store.read().unwrap();
        let live = devices.devices[0].live.clone().unwrap_or_default();
        live.activities
            .iter()
            .all(|activity| activity.key != status_key)
            .then_some(())
    });
    let (path, _, body) = setup.apns.next(seen + 1, "a new status activity");
    assert_eq!(path, format!("/3/device/{}", hex("cd")));
    assert_eq!(body["aps"]["event"], "start");
    assert_eq!(body["aps"]["attributes"]["kind"], "status");
}

/// A device that turns the status activity off gets it ended, and it does
/// not start again: the next push it gets is another activity's start.
#[test]
fn a_device_that_turns_the_status_off_gets_it_ended_and_never_restarted() {
    let mut setup = setup();
    let status_key = setup.status_key();
    let seen = setup.apns.live().len();
    setup.report(
        json!([{"key": status_key, "token": hex("34")}]),
        Some(false),
    );
    let (path, _, body) = setup.apns.next(seen, "the status end");
    assert_eq!(path, format!("/3/device/{}", hex("34")));
    assert_eq!(body["aps"]["event"], "end");
    let now = crate::app_devices::now_ms();
    setup.live.lock().unwrap().activities = vec![json!({"id": "agent:coach",
        "conversation_key": conversation_key(), "content": {"title": "Squats"},
        "started_ms": now, "updated_ms": now, "state": "active",
        "origin": {"kind": "agent", "name": "Coach", "conversation_key": conversation_key()}})];
    setup.worker.emit("live");
    let (_, _, body) = setup.apns.next(seen + 1, "the coach start");
    assert_eq!(body["aps"]["attributes"]["kind"], "agent", "{body}");
    assert!(
        setup.apns.live()[seen + 1..]
            .iter()
            .all(|(_, _, body)| body["aps"]["attributes"]["kind"] != "status"),
        "the status activity started again"
    );
}
