//! An agent in a project sandbox, through the whole plugin and a stand-in
//! worker that lists it as the host worker does: wrapped keys, pid 0, no host
//! tmux fields, `sandbox`.

use super::plugin::*;
use super::*;

pub(super) const REFUSAL: &str = "sandbox_unreachable: The sandbox groceries cannot be reached.";

fn harness(id: &str, name: &str, capabilities: &[&str], launchable: bool) -> Value {
    json!({"id": id, "name": name, "icon": {"glyph": "", "fallback": name, "color": "#89b4fa"},
           "capabilities": capabilities, "efforts": [], "launchable": launchable, "running": true})
}

/// The harnesses as the worker lists them, in its order.
pub(super) fn harnesses() -> Value {
    let mut listed = json!([
        harness(
            "codex",
            "Codex",
            &["launch", "transcripts", "usage_limits"],
            true
        ),
        harness(
            "omp",
            "OMP",
            &[
                "launch",
                "transcripts",
                "native_images",
                "native_interaction",
                "native_reports",
                "resumes_from_file",
                "resets_from_chat",
                "queues_prompts",
                "question_notes",
                "changes_model_live",
                "session_profiles"
            ],
            true
        ),
        harness(
            "claude",
            "Claude",
            &[
                "launch",
                "transcripts",
                "native_interaction",
                "mod_bridge",
                "names_messages",
                "native_reports",
                "names_at_launch",
                "resumes_from_file",
                "changes_model_live",
                "session_profiles",
                "usage_limits",
                "sandboxes"
            ],
            true
        ),
        harness(
            "opencode",
            "OpenCode",
            &["launch", "native_images", "native_interaction"],
            true
        ),
        harness("agy", "Antigravity", &[], false),
    ]);
    // Codex's logo, light and dark.
    listed[0]["icon"]["logo"] = json!({"hash": "a".repeat(64), "dark": "b".repeat(64)});
    listed
}

pub(super) fn process_key() -> String {
    key(
        "machine",
        &[
            "groceries",
            &key("process", &["boot-m", "claude", "170", "9"]),
        ],
    )
}

pub(super) fn conversation_key() -> String {
    key(
        "machine",
        &[
            "groceries",
            &key(
                "conversation",
                &["boot-m", "claude", "170", "9", "session-m"],
            ),
        ],
    )
}

/// The stand-in worker's one sandbox agent and what it serves.
pub(super) struct Sandbox {
    pub state: &'static str,
    pub refuse: bool,
    pub vanish: bool,
    pub stopped: bool,
    pub working: bool,
    pub replies: Vec<Value>,
    pub files: HashMap<String, Vec<u8>>,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self {
            state: "running",
            refuse: false,
            vanish: false,
            stopped: false,
            working: false,
            replies: Vec::new(),
            files: HashMap::new(),
        }
    }
}

use std::collections::HashMap;

impl Sandbox {
    pub(super) fn agent(&self) -> Value {
        json!({"id": "sandbox-1", "provider": "claude", "title": "Shopping",
               "state": if self.working { "running" } else { "idle" },
               "pid": 0, "process_key": process_key(), "conversation_key": conversation_key(),
               "session_id": "session-m", "project": "groceries", "updated_ms": 1_700_000_000_000_i64,
               "cwd": "/state/sandboxes/groceries/groceries", "pane": "", "window": "",
               "tmux_session_id": "", "sessions": [], "server_key": "", "managed": true,
               "sandbox": {"name": "groceries", "state": self.state, "pid": 170, "pane": "%3",
                           "window": "@1", "session": "$0", "host_pane": null}})
    }

    /// The worker's answer, as `tests/app_sandbox.py`'s stand-in gives it.
    pub(super) fn answer(&self, method: &str, params: &Value) -> Reply {
        let agent = self.agent();
        let ok = Reply::Ok;
        match method {
            "list_agents" => ok(json!({"agents": if self.stopped { vec![] } else { vec![agent] }})),
            "list_history" => {
                let mut entry = agent;
                entry["id"] = json!("history-1");
                entry["exited"] = json!(self.stopped);
                entry["resumed"] = json!(false);
                entry["named"] = json!(false);
                ok(json!({ "entries": [entry] }))
            }
            "read_agent_messages" | "prepare_agent_messages" => {
                let after = params["cursor"]
                    .as_str()
                    .and_then(|cursor| cursor.strip_prefix('c'))
                    .and_then(|n| n.parse::<usize>().ok());
                let messages = match after {
                    Some(after) if method == "read_agent_messages" => {
                        self.replies[after.min(self.replies.len())..].to_vec()
                    }
                    _ => Vec::new(),
                };
                ok(
                    json!({"id": params["id"], "cursor": format!("c{}", self.replies.len()),
                       "supported": true, "has_more": false, "reset": false, "untrusted": true,
                       "messages": messages}),
                )
            }
            "read_agent_file_image" => {
                match self.files.get(params["path"].as_str().unwrap_or("")) {
                    Some(bytes) => ok(
                        json!({"id": params["id"], "image": {"mime_type": "image/png",
                                         "data": STANDARD.encode(bytes)}}),
                    ),
                    None => Reply::Err("sandbox_unsupported: No such image in the sandbox.".into()),
                }
            }
            "read_agent_progress" => ok(
                json!({"id": params["id"], "supported": false, "cursor": "", "text": "",
                       "turn_id": null, "reset": false}),
            ),
            "read_agent_todos" => {
                ok(json!({"id": params["id"], "supported": false, "todos": null}))
            }
            "read_agent_question" => {
                ok(json!({"id": params["id"], "question": null, "images_supported": false}))
            }
            "read_agent_approval" => ok(json!({"id": params["id"], "approvals": []})),
            "read_agent" => ok(
                json!({"id": params["id"], "untrusted": true, "input_ready": true,
                                      "input_blocked_reason": null, "text": ""}),
            ),
            "interrupt_agent" if self.vanish => Reply::Cut,
            "send_message" if self.refuse => Reply::Err(REFUSAL.into()),
            "send_message" => {
                ok(json!({"id": params["id"], "submitted": true, "completed": false}))
            }
            "prompts" | "alerts" => ok(json!({ method: [] })),
            "live" => ok(json!({"activities": []})),
            "ui_contributions" => ok(json!({"version": 1, "contributions": []})),
            "deletions_list" => ok(json!({"requests": []})),
            "teams" => ok(json!({"managers": []})),
            "service_call" if params["service"] == "speech" => {
                Reply::Err("service_unknown: no service speech".into())
            }
            "harnesses" => ok(json!({ "harnesses": harnesses() })),
            "harness_logo" => ok(
                json!({"data": STANDARD.encode(if params["format"] == "png" {
                    png(4)
                } else {
                    b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()
                })}),
            ),
            "launch_options" => ok(
                json!({"default_provider": "omp", "ephemeral_after_ms": 1_800_000,
                       "master_start": false, "providers": [{"provider": "omp"}]}),
            ),
            "report_health" | "report_shown" | "set_actions" | "set_services" => ok(json!({})),
            _ => Reply::Err(format!("Unknown method {method}")),
        }
    }
}

/// A stand-in worker serving `sandbox` through `answer`, which may take a
/// call first, and the plugin against it.
pub(super) fn sandbox_plugin(
    sandbox: Arc<Mutex<Sandbox>>,
    answer: impl Fn(&Sandbox, &str, &Value) -> Option<Reply> + Send + Sync + 'static,
    apns: Option<crate::apns::ApnsSettings>,
) -> (Plugin, Arc<Worker>) {
    let (directory, state) = state();
    let worker = Worker::serve(state.join("control.sock"), move |method, params| {
        let sandbox = sandbox.lock().unwrap();
        answer(&sandbox, method, params).unwrap_or_else(|| sandbox.answer(method, params))
    });
    (Plugin::start(directory, apns, None), worker)
}

/// The chat whose topic `matches`, from the snapshot or the frames since.
pub(super) fn topic(
    socket: &mut Client,
    snapshot: &Value,
    seen: &mut Vec<Value>,
    what: &str,
    matches: impl Fn(&Value) -> bool,
) -> Value {
    if let Some(topic) = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| matches(t))
    {
        return topic.clone();
    }
    socket.until(seen, what, |f| f["type"] == "topic" && matches(&f["topic"]))["topic"].clone()
}

/// The chat's next message carrying a `mime` blob, and that blob's bytes.
fn attached(
    socket: &mut Client,
    seen: &mut Vec<Value>,
    chat: &str,
    mime: &str,
) -> (Value, Vec<u8>) {
    let message = socket.until(seen, mime, |f| {
        f["type"] == "message"
            && f["message"]["topic"] == chat
            && f["message"]["blobs"]
                .as_array()
                .is_some_and(|blobs| blobs.iter().any(|b| b["mime"] == mime))
    })["message"]
        .clone();
    let blob = message["blobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["mime"] == mime)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    write(
        socket,
        json!({"type": "fetch", "blob": blob, "request": blob}),
    );
    let fetched = socket.until(seen, "the fetch", |f| {
        matches!(f["type"].as_str(), Some("blob" | "error"))
            && [&f["blob"], &f["id"], &f["request"]].contains(&&json!(blob))
    });
    let data = STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap();
    (message, data)
}

/// The chat and history carry the sandbox; a refused prompt reads the
/// worker's sentence and the next goes; an interrupt whose sandbox link ended
/// is uncertain; a reply's image arrives inline; `/photo` reads a file inside
/// the sandbox; the chat follows the sandbox going unreachable, then stopping.
/// (Its pages' copies: the router's `sandbox_agents` tests.)
#[test]
fn a_sandbox_agents_chat_follows_its_sandbox() {
    let sandbox = Arc::new(Mutex::new(Sandbox::default()));
    let (plugin, worker) = sandbox_plugin(sandbox.clone(), |_, _, _| None, None);
    let (mut socket, _, snapshot) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    let chat = topic(&mut socket, &snapshot, &mut seen, "the sandbox chat", |t| {
        t["title"] == "Shopping" && t.get("sandbox").is_some()
    });
    assert_eq!(
        chat["sandbox"],
        json!({"name": "groceries", "state": "running"})
    );
    let chat = chat["id"].as_str().unwrap().to_owned();

    write(
        &mut socket,
        json!({"type": "agents", "request": "h", "action": "history"}),
    );
    let history = socket.until(&mut seen, "history", |f| f["request"] == "h");
    let entry = &history["value"]["entries"][0];
    assert_eq!(
        entry["sandbox"],
        json!({"name": "groceries", "state": "running"})
    );
    assert!(
        entry["conversation_key"]
            .as_str()
            .unwrap()
            .starts_with("vendetta:machine:v1/9:groceries/"),
        "{entry}"
    );

    sandbox.lock().unwrap().refuse = true;
    write(
        &mut socket,
        json!({"type": "send", "client_id": "waits", "topic": chat, "text": "buy milk"}),
    );
    socket.until(&mut seen, "why it waits", |f| {
        f.to_string()
            .contains("Waiting: the sandbox groceries cannot be reached")
    });
    sandbox.lock().unwrap().refuse = false;
    write(
        &mut socket,
        json!({"type": "send", "client_id": "sent", "topic": chat, "text": "buy bread"}),
    );
    wait_for("the next prompt was not sent", || {
        worker
            .called("send_message")
            .iter()
            .any(|call| call["text"] == "buy bread")
            .then_some(())
    });
    let sent = worker.called("send_message");
    let sent: Vec<_> = sent.iter().map(|call| &call["text"]).collect();
    assert_eq!(sent[sent.len() - 2..], ["buy milk", "buy bread"]);

    sandbox.lock().unwrap().vanish = true;
    write(
        &mut socket,
        json!({"type": "agents", "request": "i", "action": "interrupt", "args": {"topic": chat}}),
    );
    let interrupted = socket.until(&mut seen, "the interrupt", |f| f["request"] == "i");
    assert_eq!(
        (&interrupted["ok"], &interrupted["uncertain"]),
        (&json!(false), &json!(true)),
        "{interrupted}"
    );
    assert!(interrupted.get("reason").is_none(), "{interrupted}");
    sandbox.lock().unwrap().vanish = false;

    let image = png(32);
    sandbox
        .lock()
        .unwrap()
        .replies
        .push(json!({"id": "reply-1", "text": "Here is the list.",
        "images": [{"mime_type": "image/png", "data": STANDARD.encode(&image)}]}));
    worker.event(json!({"kind": "transcript", "process_key": process_key()}));
    let (message, data) = attached(&mut socket, &mut seen, &chat, "image/png");
    assert_eq!(data, image);
    let said = if message["text"] == "Here is the list." {
        message
    } else {
        socket.until(&mut seen, "the reply text", |f| {
            f["type"] == "message" && f["message"]["text"] == "Here is the list."
        })["message"]
            .clone()
    };
    assert_eq!(said["format"], "markdown");
    assert!(worker.called("read_agent_file_image").is_empty());

    let inside = "/state/sandboxes/groceries/groceries/plot.png";
    let plot = png(24);
    sandbox
        .lock()
        .unwrap()
        .files
        .insert(inside.into(), plot.clone());
    write(
        &mut socket,
        json!({"type": "send", "client_id": "photo", "topic": chat, "text": format!("/photo {inside}")}),
    );
    let (_, data) = attached(&mut socket, &mut seen, &chat, "image/png");
    assert_eq!(data, plot);
    let read: Vec<Value> = worker
        .called("read_agent_file_image")
        .iter()
        .map(|call| call["path"].clone())
        .collect();
    assert_eq!(read, [json!(inside)]);

    sandbox.lock().unwrap().state = "unreachable";
    worker.emit("agents");
    let unreachable = topic(
        &mut socket,
        &json!({"topics": []}),
        &mut seen,
        "unreachable",
        |t| t["id"] == chat && t["sandbox"]["state"] == "unreachable",
    );
    assert_eq!(unreachable["sandbox"]["name"], "groceries");

    {
        let mut sandbox = sandbox.lock().unwrap();
        sandbox.state = "stopped";
        sandbox.stopped = true;
    }
    worker.emit("agents");
    topic(
        &mut socket,
        &json!({"topics": []}),
        &mut seen,
        "exited",
        |t| t["id"] == chat && t["state"] == "exited",
    );
}

/// Any drawn picture the worker holds is fetched, whichever device's rows
/// named it; one it does not hold is refused.
#[test]
fn a_drawn_picture_the_worker_holds_is_fetched_by_any_device() {
    let held = format!("gen-{}", "e5".repeat(32));
    let unknown = format!("gen-{}", "f6".repeat(32));
    let answer_held = held.clone();
    let (plugin, _worker) = sandbox_plugin(
        Arc::new(Mutex::new(Sandbox::default())),
        move |_, method, params| match method {
            "picture_read" if params["id"] == json!(answer_held) => {
                Some(Reply::Ok(json!({"png": STANDARD.encode(png(8))})))
            }
            "picture_read" => Some(Reply::Err("not_found: no picture".into())),
            _ => None,
        },
        None,
    );
    let (mut socket, _, _) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    for (blob, found) in [
        (&held, true),
        (&unknown, false),
        (&"gen-nope".to_owned(), false),
    ] {
        write(
            &mut socket,
            json!({"type": "fetch", "blob": blob, "request": blob}),
        );
        let fetched = socket.until(&mut seen, "the fetch", |f| {
            matches!(f["type"].as_str(), Some("blob" | "error"))
                && [&f["blob"], &f["id"], &f["request"]].contains(&&json!(blob))
        });
        if found {
            assert_eq!(fetched["mime"], "image/png", "{fetched}");
            assert_eq!(
                STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
                png(8)
            );
        } else {
            assert_eq!(fetched["type"], "error", "{fetched}");
        }
    }
}

/// The plugin over a stand-in worker whose `list_history` waits, once
/// `slow` is set, until `released`: outside the sandbox's lock, so only the
/// connection that asked waits, as the worker answers a connection's calls in turn.
fn slow_history_plugin(
    held: &str,
    slow: Arc<std::sync::atomic::AtomicBool>,
    released: Arc<std::sync::atomic::AtomicBool>,
) -> (Plugin, Arc<Worker>) {
    use std::sync::atomic::Ordering;
    let held = held.to_owned();
    let sandbox = Mutex::new(Sandbox::default());
    let (directory, state) = state();
    let worker = Worker::serve(state.join("control.sock"), move |method, params| {
        match method {
            "picture_read" if params["id"] == json!(held) => {
                return Reply::Ok(json!({"png": STANDARD.encode(png(8))}));
            }
            "ui_page" => return Reply::Err("not_found: no such page".into()),
            "list_history" if slow.load(Ordering::Acquire) => {
                let until = Instant::now() + Duration::from_secs(30);
                while !released.load(Ordering::Acquire) && Instant::now() < until {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            _ => {}
        }
        sandbox.lock().unwrap().answer(method, params)
    });
    (Plugin::start(directory, None, None), worker)
}

/// Asks for a history the stand-in holds, once it is asked.
fn hold_history(socket: &mut Client, worker: &Worker, slow: &std::sync::atomic::AtomicBool) {
    let before = worker.called("list_history").len();
    slow.store(true, std::sync::atomic::Ordering::Release);
    write(
        socket,
        json!({"type": "agents", "action": "history", "request": "slow", "args": {}}),
    );
    wait_for("the slow history call", || {
        (worker.called("list_history").len() > before).then_some(())
    });
}

/// Fetches drawn picture `held`: the frame answering it, and how long it took.
fn fetch_picture(socket: &mut Client, seen: &mut Vec<Value>, held: &str) -> (Value, Duration) {
    let asked = Instant::now();
    write(
        socket,
        json!({"type": "fetch", "blob": held, "request": held}),
    );
    let fetched = socket.until(seen, "the picture", |f| {
        matches!(f["type"].as_str(), Some("blob" | "error"))
            && [&f["blob"], &f["id"], &f["request"]].contains(&&json!(held))
    });
    (fetched, asked.elapsed())
}

/// A drawn picture comes at once while a slow worker call is still running:
/// a history that waits on an unreachable worker never holds the pictures
/// rows fetch.
#[test]
fn a_drawn_picture_never_waits_behind_a_slow_worker_call() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let held = format!("gen-{}", "a7".repeat(32));
    let (slow, released) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (plugin, worker) = slow_history_plugin(&held, slow.clone(), released.clone());
    let (mut socket, _, _) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    hold_history(&mut socket, &worker, &slow);
    let (fetched, waited) = fetch_picture(&mut socket, &mut seen, &held);
    released.store(true, Ordering::Release);
    assert_eq!(fetched["mime"], "image/png", "{fetched}");
    assert!(
        waited < Duration::from_secs(3),
        "the picture waited {waited:?} behind the history"
    );
}

/// A send's page marks are read while a slow worker call is still running,
/// and the device's fetches after it never wait behind that call.
#[test]
fn a_sends_page_marks_never_wait_behind_a_slow_worker_call() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let held = format!("gen-{}", "b8".repeat(32));
    let (slow, released) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (plugin, worker) = slow_history_plugin(&held, slow.clone(), released.clone());
    let (mut socket, _, _) = pair(&plugin.fixture);
    let mut seen = Vec::new();
    hold_history(&mut socket, &worker, &slow);
    let asked = Instant::now();
    write(
        &mut socket,
        json!({"type": "send", "client_id": "marked", "text": "Look",
               "page_marks": [{"number": 1, "plugin": "diff", "page": "changes",
                               "node": "n1", "note": "Split this"}]}),
    );
    let (fetched, _) = fetch_picture(&mut socket, &mut seen, &held);
    let waited = asked.elapsed();
    let answered = socket.until(&mut seen, "the send's answer", |f| {
        matches!(f["type"].as_str(), Some("sent" | "send_failed")) && f["client_id"] == "marked"
    });
    released.store(true, Ordering::Release);
    assert_eq!(fetched["mime"], "image/png", "{fetched}");
    assert_eq!(worker.called("ui_page").len(), 1, "{answered}");
    assert!(
        waited < Duration::from_secs(3),
        "the send and the fetch after it waited {waited:?} behind the history"
    );
}
