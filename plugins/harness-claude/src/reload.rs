//! Claude sessions kept in step with the folder a target registered
//! (`tools_reload`, docs/protocol.md, "Harness tools"): a change to the
//! folder's skills reloads each idle session's plugins; new or removed
//! servers are taken up only by the sessions that predate them, each once
//! idle, as [`reloader`] says. It marks a session that waits with the
//! `reload_pending` annotation and writes each chat's note with
//! `agent_note`. It runs wherever this plugin does: on the host, and in a
//! sandbox's own worker.
mod reloader;

use anyhow::Result;
pub use reloader::Applied;
use reloader::{CONFIRM, Reloader, SETTLED, Session};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use vendetta_harness::wire::{ReloadSession, Reloaded};
use vendetta_protocol_rt::{Client, Heartbeat};

/// How long a note or a mark may wait for the worker: below the plugin's heartbeat.
const CALL_WAIT: Duration = Duration::from_secs(5);

/// The harness whose sessions it reloads.
const PROVIDER: &str = "claude";
/// How often the pass runs; `VENDETTA_TEST_SHARED_TICK_MS` in a test.
const TICK: Duration = Duration::from_secs(2);
/// Reloads one pass sends, each bounded by `SEND`: the pass stays well within
/// its heartbeat.
const PER_PASS: usize = 6;
const SEND: Duration = Duration::from_secs(20);
const HUNG: Duration = Duration::from_secs(300);

/// What this plugin holds while it runs.
#[derive(Default)]
struct State {
    reloader: Reloader,
    /// The conversations annotated `reload_pending` now.
    annotated: BTreeSet<String>,
}

struct Shared {
    /// Background pass: `list_agents`, `send_message`, `annotate_agents`, `agent_note`.
    client: Mutex<Arc<Client>>,
    /// `tools_reload`'s own `list_agents`: kept off `client` so a slow
    /// `send_message` (`/reload-plugins --force`) in `pass` never blocks a
    /// newer `tools_reload` behind it on the worker's per-connection loop.
    rpc_client: Client,
    state: Mutex<State>,
    kept_path: PathBuf,
}

impl Shared {
    fn client(&self) -> Arc<Client> {
        self.client.lock().unwrap().clone()
    }
}

fn connect() -> Result<Client> {
    Client::from_env("harness-claude-reload")
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Starts the pass beside the harness; any failure ends the plugin, for its
/// supervisor to restart.
pub fn start() {
    let spawned = std::thread::Builder::new()
        .name("claude-reload".into())
        .spawn(|| {
            if let Err(error) = run() {
                eprintln!("vendetta-harness-claude: reloads: {error:#}");
                std::process::exit(1);
            }
        });
    if let Err(error) = spawned {
        eprintln!("vendetta-harness-claude: reloads: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let kept_path =
        vendetta_protocol_rt::state_directory().join("harness-claude/shared-reload.json");
    let mut state = State::default();
    state.reloader.kept = reloader::load(&kept_path);
    let shared = Arc::new(Shared {
        client: Mutex::new(Arc::new(connect()?)),
        rpc_client: Client::from_env("harness-claude-reload-rpc")?,
        state: Mutex::new(state),
        kept_path,
    });
    let _ = SHARED.set(shared.clone());
    let heartbeat = Heartbeat::new("Claude reloads", HUNG);
    let tick = vendetta_protocol::timer("SHARED_TICK", TICK);
    loop {
        heartbeat.beat();
        anyhow::ensure!(
            !shared.client().closed() && !shared.rpc_client.closed(),
            "Control connection closed"
        );
        std::thread::sleep(tick);
        if let Err(error) = pass(&shared) {
            eprintln!("vendetta-harness-claude: reloads: {error:#}");
        }
        hand_on(&shared);
    }
}

/// `tools_reload` of `target` holding `now`: when its skills or gateway differ
/// from the last applied, the sessions that predate it reload once idle (named
/// `pending`, or `reloading` while one is on its way). A session the reload
/// cannot reach is noted to restart once, by this plugin.
pub fn reload(target: &str, now: &Applied) -> Result<Reloaded> {
    let Some(shared) = SHARED.get() else {
        return Ok(Reloaded::default());
    };
    // The call's own deadline is 5 s (crates/harness/src/rpc.rs).
    let live = live(&shared.rpc_client, Duration::from_secs(3))?;
    let mut state = shared.state.lock().unwrap();
    let sessions = state.reloader.ask(target, now, &live, |session| {
        helper(shared, (&session.provider, session.pid, &session.start)).is_some()
    });
    // A session that must restart was noted once by the reloader; it is not named.
    let sessions = sessions
        .iter()
        .filter_map(|session| {
            Some(ReloadSession {
                conversation_key: session["conversation_key"].as_str()?.to_owned(),
                state: match session["state"].as_str()? {
                    "reloading" => "reloading",
                    "pending" => "pending",
                    _ => return None,
                }
                .to_owned(),
            })
        })
        .collect::<Vec<_>>();
    Ok(Reloaded {
        needed: !sessions.is_empty(),
        sessions,
    })
}

fn live(client: &Client, wait: Duration) -> Result<Vec<Session>> {
    let listed = client.call_timeout("list_agents", json!({}), wait)?;
    Ok(reloader::sessions(&listed, PROVIDER))
}

fn helper(_shared: &Shared, session_or: (&str, u32, &str)) -> Option<String> {
    reloader::helper(
        &vendetta_protocol_rt::records_directory(),
        session_or.0,
        session_or.1,
        session_or.2,
    )
}

/// One pass over the sessions waiting for a reload.
fn pass(shared: &Shared) -> Result<()> {
    if shared.state.lock().unwrap().reloader.pending.is_empty() {
        return Ok(());
    }
    let client = shared.client();
    let live = live(&client, Duration::from_secs(20))?;
    let mut work = Vec::new();
    {
        let mut state = shared.state.lock().unwrap();
        let reloader = &mut state.reloader;
        reloader.retain(&live);
        let settled = vendetta_protocol::timer("SHARED_SETTLED", SETTLED);
        for session in &live {
            let Some(pending) = reloader.pending.get_mut(&session.process_key) else {
                continue;
            };
            pending.id = session.id.clone();
            if !session.idle {
                pending.idle_since = None;
                continue;
            }
            let since = *pending.idle_since.get_or_insert_with(Instant::now);
            if pending.dispatched.is_none() && since.elapsed() >= settled && work.len() < PER_PASS {
                work.push((session.process_key.clone(), pending.clone()));
            }
        }
    }
    for (key, pending) in work {
        let before = helper(shared, (&pending.provider, pending.pid, &pending.start));
        // No Mod connection: nothing can reload it in place.
        if before.is_none() {
            shared.state.lock().unwrap().reloader.give_up(&key);
            continue;
        }
        let text = "/reload-plugins --force";
        let sent = client.call_timeout(
            "send_message",
            json!({"id": pending.id, "text": text, "require_idle": true}),
            SEND,
        );
        let refused = matches!(&sent, Ok(receipt) if receipt["submitted"] != true);
        let mut state = shared.state.lock().unwrap();
        state.reloader.sent(&key, &pending.applied, refused, before);
        drop(state);
        // The reload restarts the Mod, which loses its answer, and the worker ends the
        // connection of a call it can't answer. The rest go with the next pass, by the new
        // one's handles.
        if sent.is_err() && client.closed() {
            *shared.client.lock().unwrap() = Arc::new(connect()?);
            break;
        }
    }
    // Confirmations: the Mod registered again after the command.
    let mut state = shared.state.lock().unwrap();
    let reloader = &mut state.reloader;
    let mut done = Vec::new();
    for (key, pending) in &reloader.pending {
        let Some((at, before)) = &pending.dispatched else {
            continue;
        };
        let now = helper(shared, (&pending.provider, pending.pid, &pending.start));
        if now.is_some() && now != *before {
            done.push((key.clone(), true));
        } else if at.elapsed() >= CONFIRM {
            done.push((key.clone(), false));
        }
    }
    for (key, confirmed) in done {
        if !confirmed {
            eprintln!(
                "vendetta-harness-claude: the reload of {key} was not confirmed; it is not sent again"
            );
            reloader.give_up(&key);
            continue;
        }
        let Some(pending) = reloader.pending.remove(&key) else {
            continue;
        };
        reloader
            .kept
            .loaded
            .insert(key.clone(), pending.applied.clone());
        reloader.note(&pending.conversation_key, "Reloaded to pick up new tools");
    }
    Ok(())
}

/// Hands the worker what changed: `reload_pending` on the sessions waiting
/// for the admin's reload, new notes, and what is kept across a restart.
fn hand_on(shared: &Shared) {
    let (marks, notes, kept) =
        {
            let mut state = shared.state.lock().unwrap();
            let forced = state.reloader.forced();
            let mut marks: Vec<Value> = forced
                .difference(&state.annotated)
                .map(|key| json!({"conversation_key": key, "key": "reload_pending", "value": true}))
                .collect();
            marks.extend(state.annotated.difference(&forced).map(
                |key| json!({"conversation_key": key, "key": "reload_pending", "value": null}),
            ));
            let notes = std::mem::take(&mut state.reloader.outbox);
            (marks, notes, state.reloader.kept.clone())
        };
    if !marks.is_empty() {
        match shared.client().call_timeout(
            "annotate_agents",
            json!({"set": marks.clone()}),
            CALL_WAIT,
        ) {
            Ok(_) => {
                let mut state = shared.state.lock().unwrap();
                for mark in &marks {
                    let key = mark["conversation_key"].as_str().unwrap_or_default();
                    if mark["value"].is_null() {
                        state.annotated.remove(key);
                    } else {
                        state.annotated.insert(key.to_owned());
                    }
                }
            }
            Err(error) => eprintln!("vendetta-harness-claude: reload_pending: {error:#}"),
        }
    }
    // Keep the reloads on disk before emitting the note event that signals completion.
    if let Err(error) = save_if_changed(shared, &kept) {
        eprintln!("vendetta-harness-claude: keep the reloads: {error:#}");
    }
    for (key, text) in notes {
        // A note is written once; one the worker refused is not retried.
        if let Err(error) = shared.client().call_timeout(
            "agent_note",
            json!({"conversation_key": key, "text": text}),
            CALL_WAIT,
        ) {
            eprintln!("vendetta-harness-claude: a chat's note: {error:#}");
        }
    }
}

fn save_if_changed(shared: &Shared, kept: &reloader::Kept) -> Result<()> {
    static SAVED: Mutex<Option<reloader::Kept>> = Mutex::new(None);
    let mut saved = SAVED.lock().unwrap();
    if saved.as_ref() == Some(kept) {
        return Ok(());
    }
    reloader::save(&shared.kept_path, kept)?;
    *saved = Some(kept.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::UnixListener,
        sync::mpsc,
    };

    /// Stand-in control server that handles one request at a time per
    /// connection, as the real worker does (`src/control/server/session.rs`).
    fn spawn_mock_control(
        handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static,
    ) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let frame: Value = serde_json::from_str(&line).unwrap();
                        line.clear();
                        let id = frame["id"].as_u64().unwrap();
                        let method = frame["method"].as_str().unwrap();
                        let result = if method == "hello" {
                            json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "", "build": ""})
                        } else {
                            handler(method, &frame["params"])
                        };
                        // As the worker ends a call whose outcome it can't know.
                        if result == "unknown" {
                            return;
                        }
                        let reply = json!({"type": "response", "id": id, "result": result});
                        writeln!(writer, "{reply}").unwrap();
                        writer.flush().unwrap();
                    }
                });
            }
        });
        (dir, path)
    }

    #[test]
    fn slow_send_message_does_not_block_tools_reload_list_agents() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));

        let (_dir, sock) = spawn_mock_control(move |method, _| match method {
            "send_message" => {
                if let Some(tx) = started_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
                json!({"submitted": true})
            }
            "list_agents" => json!({"agents": []}),
            _ => json!({}),
        });

        let shared = Arc::new(Shared {
            client: Mutex::new(Arc::new(
                Client::connect(&sock, "harness-claude-reload").unwrap(),
            )),
            rpc_client: Client::connect(&sock, "harness-claude-reload-rpc").unwrap(),
            state: Mutex::new(State::default()),
            kept_path: _dir.path().join("shared-reload.json"),
        });

        let bg = shared.clone();
        let send_thread = std::thread::spawn(move || {
            bg.client()
                .call_timeout(
                    "send_message",
                    json!({"id": "a", "text": "/reload-plugins --force", "require_idle": true}),
                    Duration::from_secs(5),
                )
                .unwrap()
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // While `send_message` is blocked on `shared.client`, `rpc_client` answers immediately.
        let sessions = live(&shared.rpc_client, Duration::from_millis(500)).unwrap();
        assert!(sessions.is_empty());

        let _ = release_tx.send(());
        let reply = send_thread.join().unwrap();
        assert_eq!(reply["submitted"], true);
    }

    /// The reload restarts the Mod, so its answer is lost: the chat still gets its note, once.
    #[test]
    fn a_reload_whose_answer_is_lost_is_noted() {
        let dir = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let start = vendetta_protocol_rt::process::process_start(pid);
        let key = vendetta_protocol::process_key(
            vendetta_protocol_rt::process::boot_id(),
            PROVIDER,
            pid,
            &start,
        );
        let listed = json!({"agents": [{"id": "a", "provider": PROVIDER, "process_key": key,
            "conversation_key": "conv-1", "pid": pid, "state": "idle"}]});
        let prefix = vendetta_harness::native::record_prefix(PROVIDER, pid, &start);
        let seen = Arc::new(Mutex::new(Vec::new()));
        // SAFETY: each test runs in a process of its own; no other thread reads it yet.
        unsafe {
            std::env::set_var("XDG_STATE_HOME", dir.path().join("state"));
            std::env::set_var("XDG_RUNTIME_DIR", dir.path().join("run"));
            std::env::set_var("VENDETTA_TEST_SHARED_SETTLED_MS", "0");
        }
        let records = vendetta_protocol_rt::records_directory();
        std::fs::create_dir_all(&records).unwrap();
        let helper = move |name: &str| {
            std::fs::write(records.join(format!("{prefix}{name}.json")), "{}").unwrap();
        };
        helper("1");
        let (_sock_dir, sock) = spawn_mock_control({
            let (listed, seen) = (listed.clone(), seen.clone());
            move |method, params| match method {
                "list_agents" => listed.clone(),
                "send_message" => {
                    seen.lock().unwrap().push("sent".to_owned());
                    helper("2");
                    json!("unknown")
                }
                "agent_note" => {
                    let note = params["text"].as_str().unwrap().to_owned();
                    seen.lock().unwrap().push(note);
                    json!({})
                }
                _ => json!({}),
            }
        });
        // SAFETY: as above; the control stand-in reads no variable.
        unsafe { std::env::set_var(vendetta_protocol::SOCKET_ENV, &sock) };
        let shared = Shared {
            client: Mutex::new(Arc::new(connect().unwrap())),
            rpc_client: Client::connect(&sock, "harness-claude-reload-rpc").unwrap(),
            state: Mutex::new(State::default()),
            kept_path: dir.path().join("shared-reload.json"),
        };
        let now = Applied {
            skills: "sha256:new".into(),
            gateway: true,
        };
        let sessions = reloader::sessions(&listed, PROVIDER);
        assert_eq!(sessions.len(), 1);
        (shared.state.lock().unwrap().reloader).ask("sandbox:demo", &now, &sessions, |_| true);
        for _ in 0..2 {
            pass(&shared).unwrap();
            hand_on(&shared);
            assert!(!shared.client().closed());
        }
        let seen = seen.lock().unwrap();
        assert_eq!(*seen, ["sent", "Reloaded to pick up new tools"]);
    }

    #[test]
    fn hand_on_saves_kept_file_before_sending_agent_note() {
        let dir = tempfile::tempdir().unwrap();
        let kept_path = dir.path().join("shared-reload.json");
        let kept_path_check = kept_path.clone();
        let (seen_tx, seen_rx) = mpsc::channel::<bool>();
        let seen_tx = Arc::new(Mutex::new(Some(seen_tx)));

        let (_sock_dir, sock) = spawn_mock_control(move |method, _| {
            if method == "agent_note"
                && let Some(tx) = seen_tx.lock().unwrap().take()
            {
                let _ = tx.send(kept_path_check.is_file());
            }
            json!({})
        });

        let mut state = State::default();
        state.reloader.kept.applied.insert(
            "sandbox:demo".into(),
            Applied {
                skills: "sha256:empty".into(),
                gateway: false,
            },
        );
        state
            .reloader
            .note("conv-1", "Reloaded to pick up new tools");

        let shared = Shared {
            client: Mutex::new(Arc::new(
                Client::connect(&sock, "harness-claude-reload").unwrap(),
            )),
            rpc_client: Client::connect(&sock, "harness-claude-reload-rpc").unwrap(),
            state: Mutex::new(state),
            kept_path,
        };

        hand_on(&shared);
        assert!(
            seen_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "shared-reload.json must be written before agent_note emits Event::Notes"
        );
    }
}
