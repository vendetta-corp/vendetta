//! `people_overview` and `people_connect` on one worker of the test's (once
//! the worker half of `tests/people_overview.py`): four people in the
//! admin's registry, none of whose workers runs. Ana and boris each have a
//! stand-in worker on the socket the admin's link calls them on, saying
//! hello, its build (ana's an older one), its projects, its providers, and a
//! pairing code; a scripted plugin that `exposes` reports their addresses as
//! the Tailscale plugin does: ana's answering, boris's waiting for approval,
//! cleo's endpoint down; dana's add stopped at a step.

use super::people::admin;
use super::*;
use crate::world::worker::Worker;

/// What a person's worker answers the admin's link, by method.
pub(crate) fn peer_answers(
    name: &str,
    display: &str,
    build: &str,
    projects: &[(&str, &str)],
    providers: Value,
    code: &str,
) -> Value {
    json!({
        "peer_hello": {"name": name, "display_name": display, "admin": false, "version": "0", "build": build},
        "subscribe": {},
        "list_agents": {"agents": []},
        "list_history": {"entries": []},
        "overview": {"attention": [], "running": [], "ready": [], "ended": []},
        "teams": {"teams": [], "managers": []},
        "shares_with_me": {"by": display, "person": name, "shares": []},
        "prompts": {"prompts": []},
        "projects": {"projects": projects.iter().map(|(project, state)| {
            json!({"name": project, "sandbox": {"name": project, "state": state}})
        }).collect::<Vec<_>>()},
        "provider_summaries": {"providers": providers},
        "pair": {"code": code, "qr": format!("https://port.example/#pair={code}"),
                 "web_url": "https://port.example/", "expires_ms": 1_795_000_600_000u64},
        "directory": {},
    })
}

/// What a stand-in worker was asked: each method with its params.
pub(crate) type Asked = std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>;

/// A person's worker on the socket the admin's link calls: `answers` by method.
pub(crate) fn stand_in_peer(path: &Path, answers: Value) -> Asked {
    let asked = Asked::default();
    let kept = asked.clone();
    for folder in path.ancestors().skip(1).take(3) {
        private(folder);
    }
    let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (answers, asked) = (answers.clone(), kept.clone());
            std::thread::spawn(move || {
                use std::io::{BufRead, Write};
                let mut writer = stream.try_clone().unwrap();
                for line in std::io::BufReader::new(stream).lines() {
                    let Ok(line) = line else { return };
                    let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                        return;
                    };
                    if frame["type"] != "request" {
                        continue;
                    }
                    let method = frame["method"].as_str().unwrap_or_default();
                    asked
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), frame["params"].clone()));
                    let result = if method == "hello" {
                        json!({"protocol": 1, "tmux_socket": "/nonexistent"})
                    } else {
                        answers.get(method).cloned().unwrap_or_else(|| json!({}))
                    };
                    let response = json!({"type": "response", "id": frame["id"], "result": result});
                    if writer
                        .write_all(format!("{response}\n").as_bytes())
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    asked
}

/// A person's app endpoint that answers every request.
fn endpoint_up(port: u16) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            use std::io::{Read, Write};
            let mut stream = stream;
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        }
    });
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn people_overview_shows_each_person_their_address_and_how_to_connect() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../fixtures/kit/people_overview.json")).unwrap();
    let (dir, instance) = super::worker::folders("admin");
    let state = instance.run(vendetta_protocol_rt::state_directory);
    private(&state);
    let ports: std::collections::HashMap<&str, u16> = ["ana", "boris", "cleo", "dana"]
        .map(|name| (name, free_port()))
        .into();
    let person = |name: &str, display: &str, registered: &str, more: Value| {
        let mut person = json!({"name": name, "port": ports[name],
            "public_url": format!("wss://host.example.ts.net:{}/v1", ports[name]),
            "state": registered, "created": "2026-11-22T00:00:00Z", "display_name": display, "master": true});
        person
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        person
    };
    std::fs::write(
        state.join("instances.json"),
        json!({"instances": [
            person("ana", "Ana", "ready", json!({})),
            person("boris", "Boris", "ready", json!({})),
            person("cleo", "Cleo", "ready", json!({"master": false})),
            person("dana", "Dana", "adding", json!({"failed_step": "master"})),
        ]})
        .to_string(),
    )
    .unwrap();
    let sharing = state.join("sharing.json");
    std::fs::write(
        &sharing,
        json!({"entries": [{"to": "person:ana", "what": "claude"}, {"to": "person:ana", "what": "voice"},
                           {"to": "person:boris", "what": "claude"}]})
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(
        &sharing,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let links = instance.run(|| vendetta_protocol_rt::dirs::var_os("XDG_RUNTIME_DIR"));
    let links = PathBuf::from(links.unwrap()).join("vendetta/links");
    let acme = json!([
        {"id": "acme", "name": "Acme Code", "icon": {"symbol": "code"}, "origin": "own",
         "state": {"status": "connected", "account": "ana-acme"}, "actions": []},
        {"id": "other", "name": "Other", "icon": {"symbol": "box"}, "origin": "own",
         "state": {"status": "not_connected"}, "actions": []},
    ]);
    let current = instance.run(|| vendetta_people::people::sharing::build().to_owned());
    let admin = admin();
    stand_in_peer(
        &links.join("ana").join(format!("{admin}.sock")),
        peer_answers(
            "ana",
            "Ana",
            "0000000000000000",
            &[("pinebox", "running"), ("chats", "running")],
            acme,
            "K7Q-2MX",
        ),
    );
    stand_in_peer(
        &links.join("boris").join(format!("{admin}.sock")),
        peer_answers(
            "boris",
            "Boris",
            &current,
            &[("shop", "stopped")],
            json!([]),
            "2MX-K7Q",
        ),
    );
    for name in ["ana", "boris"] {
        endpoint_up(ports[name]);
    }
    let path = dir.path().to_path_buf();
    // The scripted plugin in its config from the start: it runs at once.
    let config = format!(
        "[people]\nmaster = false\n{}exposes = true\n",
        super::worker_agents::scripted_plugin(&instance, &path)
    );
    let worker = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    let fix_steps = fixture["overview"]["people"][1]["fix"]["steps"].clone();
    worker
        .plugin_call(Some((
            "expose_report",
            json!({
                "node": {"host": "host.example.ts.net", "tags": ["tag:vendetta"]},
                "targets": [
                    {"id": "instance:ana", "port": ports["ana"], "port_state": "served", "service": "svc:vendetta-ana",
                     "host": "vendetta-ana.example.ts.net", "state": "answering"},
                    {"id": "instance:boris", "port": ports["boris"], "port_state": "served",
                     "service": "svc:vendetta-boris", "host": "vendetta-boris.example.ts.net", "state": "waiting",
                     "fix_steps": fix_steps},
                    {"id": "instance:cleo", "port": ports["cleo"], "port_state": "served",
                     "service": "svc:vendetta-cleo", "host": "vendetta-cleo.example.ts.net", "state": "answering"},
                ],
            }),
        )))
        .unwrap();
    let owner = worker.owner();
    let call = |method: &str, params: Value| worker.as_agent(&owner, method, params);
    let people = || -> std::collections::HashMap<String, Value> {
        call("people_overview", json!({})).unwrap()["people"]
            .as_array()
            .unwrap()
            .iter()
            .map(|person| (person["name"].as_str().unwrap().to_owned(), person.clone()))
            .collect()
    };
    wait("ana and boris link", || {
        let people = people();
        let linked = |name: &str| {
            people[name]["status"] == "online"
                && people[name]["projects"]
                    .as_array()
                    .is_some_and(|projects| !projects.is_empty())
        };
        linked("ana") && !people["ana"]["account"].is_null() && linked("boris")
    });
    let listed = call("people_overview", json!({})).unwrap();
    for key in fixture["overview"].as_object().unwrap().keys() {
        assert!(listed.get(key).is_some(), "{key} missing: {listed}");
    }
    let people = people();
    for (name, row) in &people {
        // Optional fields are left out while empty, as in the app's frames.
        for key in fixture["overview"]["people"][0].as_object().unwrap().keys() {
            assert!(
                row.get(key).is_some() || ["setup", "fix", "account"].contains(&key.as_str()),
                "{name} lacks {key}"
            );
        }
    }

    // A live person: online, their one address, an older build, their account, line, and projects.
    let ana = &people["ana"];
    assert_eq!(
        ana["address"],
        json!({"state": "live", "url": "https://vendetta-ana.example.ts.net/"})
    );
    assert!(
        ana.get("fix").is_none_or(Value::is_null) && ana.get("setup").is_none_or(Value::is_null),
        "{ana}"
    );
    assert_eq!(ana["outdated"], true, "{ana}");
    assert_eq!(ana["master"], true, "{ana}");
    assert!(
        ana["master_off_confirm"]
            .as_str()
            .unwrap()
            .contains("can be resumed"),
        "{ana}"
    );
    assert_eq!(ana["account"], "Acme Code ana-acme");
    assert_eq!(
        ana["projects"],
        json!([{"name": "pinebox", "owner": "ana", "shared_with_me": false, "state": "running"}])
    );
    assert_eq!(ana["line"], "Claude · Voice · 1 project");
    let pinebox: Vec<_> = ana["project_sharing"]["pinebox"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["what"].clone())
        .collect();
    assert_eq!(pinebox, [json!("claude")], "{ana}");

    // An address waiting for approval: the Fix steps as a list.
    let boris = &people["boris"];
    assert_eq!(
        boris["address"],
        json!({"state": "fix", "url": "https://vendetta-boris.example.ts.net/"})
    );
    assert_eq!(boris["outdated"], false, "{boris}");
    let fix = &boris["fix"];
    assert_eq!(fix["title"], "Fix Boris's address", "{fix}");
    assert_eq!(
        fix["steps"], fixture["overview"]["people"][1]["fix"]["steps"],
        "{fix}"
    );
    assert!(
        fix["steps"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with("/admin/services/new?name=vendetta-boris")
    );
    assert!(
        fix["steps"][2]["copy"]
            .as_str()
            .unwrap()
            .contains("\"svc:vendetta-boris\"")
    );
    assert_eq!(
        fix["note"],
        format!(
            "Boris can use host.example.ts.net:{} until then.",
            ports["boris"]
        )
    );
    assert!(boris.get("account").is_none_or(Value::is_null), "{boris}");

    // Offline: the address they would have; an add that stopped: setting up.
    let (cleo, dana) = (&people["cleo"], &people["dana"]);
    assert_eq!(cleo["status"], "offline", "{cleo}");
    assert_eq!(cleo["master"], false, "{cleo}");
    assert_eq!(
        cleo["address"],
        json!({"state": "offline", "url": "https://vendetta-cleo.example.ts.net/"})
    );
    assert_eq!(cleo["line"], "", "{cleo}");
    assert_eq!(dana["status"], "setting_up", "{dana}");
    assert_eq!(dana["setup"]["state"], "failed", "{dana}");
    assert_eq!(dana["setup"]["step"], "master", "{dana}");

    // people_connect: the one address, a new code, the QR, the invite, and
    // the port address only while it needs fixing.
    assert_eq!(
        call("people_connect", json!({"name": "ana"})).unwrap(),
        json!({"url": "https://vendetta-ana.example.ts.net/", "code": "K7Q-2MX",
               "qr": "vendetta://pair?url=wss://vendetta-ana.example.ts.net/v1&code=K7Q-2MX",
               "expires_ms": 1_795_000_600_000u64,
               "invite": "In the Vendetta app on your iPhone, enter vendetta-ana.example.ts.net and K7Q-2MX."})
    );
    let connect = call("people_connect", json!({"name": "boris"})).unwrap();
    assert_eq!(
        connect["url"], "https://vendetta-boris.example.ts.net/",
        "{connect}"
    );
    assert_eq!(
        connect["fallback_url"],
        format!("https://host.example.ts.net:{}/", ports["boris"])
    );
    let refused = call("people_connect", json!({"name": "cleo"})).unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("peer_unreachable"),
        "{refused:#}"
    );
}

/// A person's endpoint that takes the connection and never answers, as one
/// whose worker is stopping does: the overview asks every such endpoint at
/// once and answers well inside a stop's patience (it once took 3 s each,
/// and a stop waited on it).
#[test]
fn people_overview_never_waits_long_on_endpoints_that_do_not_answer() {
    let (dir, instance) = super::worker::folders("admin");
    let state = instance.run(vendetta_protocol_rt::state_directory);
    private(&state);
    let names = ["ana", "boris", "cleo", "dana", "eve"];
    // Bound, listening, never accepting: a connect succeeds and a read waits.
    let silent: Vec<std::net::TcpListener> = names
        .iter()
        .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let people: Vec<Value> = names
        .iter()
        .zip(&silent)
        .map(|(name, listener)| {
            let port = listener.local_addr().unwrap().port();
            json!({"name": name, "port": port, "public_url": format!("wss://host.example.ts.net:{port}/v1"),
                   "state": "ready", "created": "2026-11-22T00:00:00Z", "display_name": name, "master": false})
        })
        .collect();
    std::fs::write(
        state.join("instances.json"),
        json!({ "instances": people }).to_string(),
    )
    .unwrap();
    let path = dir.path().to_path_buf();
    let config = format!(
        "[people]\nmaster = false\n{}exposes = true\n",
        super::worker_agents::scripted_plugin(&instance, &path)
    );
    let worker = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    let owner = worker.owner();
    // The people's links come up a moment after the worker.
    wait("people are available", || {
        worker
            .as_agent(&owner, "people_overview", json!({}))
            .is_ok()
    });
    let started = std::time::Instant::now();
    let listed = worker
        .as_agent(&owner, "people_overview", json!({}))
        .unwrap();
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(1),
        "people_overview took {took:?}"
    );
    let listed = listed["people"].as_array().unwrap();
    assert_eq!(listed.len(), names.len(), "{listed:?}");
    assert!(
        listed.iter().all(|person| person["status"] == "offline"),
        "{listed:?}"
    );
}
