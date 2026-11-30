//! Driven only by tests/tmux_telegram_lifecycle.py on its private owned socket. The
//! test process is the supervised plugin of an owned worker serving that socket.
#[allow(unused_imports)]
use anyhow::{Context, Result, bail, ensure};
#[allow(unused_imports)]
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[allow(unused_imports)]
use serde_json::{Value, json};
#[allow(unused_imports)]
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_chat_router::router::*;
use vendetta_chat_router::testing::*;
#[allow(unused_imports)]
use vendetta_chat_router::{
    Destination, Format, HistoryCursor, Incoming, InputOutcome, RenameOutcome, Transport,
    backend::Backend,
};
#[allow(unused_imports)]
use vendetta_media::Image;
#[allow(unused_imports)]
use vendetta_protocol::{Deletion, DeletionState};

/// The owned worker passes its control socket to the plugin it supervises.
pub(super) fn owned_backend() -> Backend {
    Backend::Client(Arc::new(
        vendetta_protocol::Client::from_env(crate::PLUGIN).unwrap(),
    ))
}

fn owned_router(has_master: bool) -> (PathBuf, Router) {
    let get = |name| std::env::var(name).expect(name);
    let socket = PathBuf::from(get("VENDETTA_LIFECYCLE_SOCKET"));
    let owned = socket.parent().unwrap().canonicalize().unwrap();
    assert_eq!(owned.parent(), Some(Path::new("/tmp")));
    assert!(
        owned
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("vendetta-telegram-lifecycle-")
    );
    let metadata = fs::symlink_metadata(&owned).unwrap();
    assert_eq!(metadata.mode() & 0o777, 0o700);
    assert_eq!(metadata.uid(), vendetta_protocol::process::uid());
    let socket_metadata = fs::symlink_metadata(&socket).unwrap();
    assert!(!socket_metadata.file_type().is_symlink());
    assert_eq!(socket_metadata.uid(), metadata.uid());
    let directory = owned.join("state/vendetta/notifications");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let state_path = directory.join("messaging-telegram-123-42.json");
    let stop = Arc::new(AtomicBool::new(false));
    let settings = crate::TelegramSettings {
        owner_id: 42,
        token: vendetta_credentials::TokenSource::Env {
            env: "UNUSED_SYNTHETIC_LIFECYCLE_TOKEN".into(),
        },
    };
    let transport = crate::telegram::Telegram::connect_for_test(
        &settings,
        stop.clone(),
        &get("VENDETTA_LIFECYCLE_API"),
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let loaded =
        vendetta_chat_router::plugin::load::<serde::de::IgnoredAny>(None, crate::PLUGIN).unwrap();
    let backend = owned_backend();
    // Voice notes go to the owned worker's loopback transcription service,
    // when the smoke configures one.
    let control = PathBuf::from(get(vendetta_protocol::SOCKET_ENV));
    let worker = vendetta_protocol::Client::connect(&control, crate::PLUGIN).unwrap();
    let transcription =
        vendetta_transcription::Worker::offered(&worker, control.clone(), crate::PLUGIN).unwrap();
    // As the plugin's main does: the worker asks which chats are bound.
    static SERVICE: std::sync::Once = std::sync::Once::new();
    SERVICE.call_once(|| {
        crate::service::start(&control, crate::PLUGIN, None, directory.clone()).unwrap()
    });
    let mut router = Router::open(
        state_path,
        backend,
        Box::new(transport),
        has_master,
        stop,
        transcription.map(|worker| Box::new(worker) as _),
    )
    .unwrap();
    router.configure_sessions(loaded.master.sessions.clone());
    let options = worker
        .call("launch_options", serde_json::json!({}))
        .unwrap();
    router.configure_harnesses(worker.harnesses().unwrap());
    router.configure_default_provider(vendetta_chat_router::testing::default_provider(&options));
    router.configure_master_start(options["master_start"] == true);
    router.configure_launch_providers(vendetta_chat_router::testing::launch_providers(&options));
    (owned, router)
}

#[test]
#[ignore = "requires parent-owned real OMP and loopback Telegram fixtures"]
fn telegram_owned_lifecycle_smoke() {
    let (owned, mut router) = owned_router(false);
    let ids: Vec<String> =
        serde_json::from_str(&std::env::var("VENDETTA_LIFECYCLE_IDS").unwrap()).unwrap();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(router.state.topics.is_empty());
    let agents = router.discover().unwrap();
    assert_eq!(agents.len(), 2);
    assert!(
        agents
            .iter()
            .all(|agent| agent.provider == "omp" && ids.contains(&agent.session_id))
    );
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut rejected_offsets = Vec::new();
    while !owned.join("finish").exists() {
        assert!(
            Instant::now() < deadline,
            "Python lifecycle driver timed out"
        );
        tick_status(&mut router, &owned, &mut rejected_offsets);
        std::thread::sleep(Duration::from_millis(50));
    }
    let agents = router.discover().unwrap();
    assert!(
        agents.is_empty(),
        "Both explicitly selected seeds must exit"
    );
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .filter(|topic| topic.deleted)
            .count(),
        2
    );
    println!(
        "PASS real Router + Control + Telegram and chooser lifecycle; both exact topics deleted"
    );
}

/// Asks the worker for its transcription again now and then, as the plugin's
/// own loop does: a router opened before the speech plugin served it has none.
fn recheck_transcription(router: &mut Router) {
    static CHECKED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let mut checked = CHECKED.lock().unwrap();
    if checked.is_some_and(|at| at.elapsed() < vendetta_chat_router::voice_recheck()) {
        return;
    }
    *checked = Some(Instant::now());
    let control = PathBuf::from(std::env::var(vendetta_protocol::SOCKET_ENV).unwrap());
    if let Ok(client) = vendetta_protocol::Client::connect(&control, crate::PLUGIN) {
        if let Ok(offered) =
            vendetta_transcription::Worker::offered(&client, control.clone(), crate::PLUGIN)
        {
            router.offer_worker_transcription(offered.map(|worker| Box::new(worker) as _));
        }
        client.close();
    }
}

fn tick_status(router: &mut Router, owned: &Path, rejected_offsets: &mut Vec<i64>) {
    recheck_transcription(router);
    let reset_pending = router
        .state
        .topics
        .iter()
        .any(|topic| matches!(topic.pending, Some(Pending::ConversationReset { .. })));
    // When this tick began: whatever the tick decides on time has happened by its status.
    let tick_ms = chrono::Utc::now().timestamp_millis();
    if let Err(error) = router.tick()
        && !reset_pending
        && !router
            .state
            .topics
            .iter()
            .any(|topic| matches!(topic.pending, Some(Pending::ConversationReset { .. })))
        && !(owned.join("expect-pending-delivery").exists()
            && router
                .state
                .topics
                .iter()
                .any(|topic| matches!(topic.pending, Some(Pending::Reply { .. }))))
    {
        let expected: i64 = fs::read_to_string(owned.join("expected-rejection"))
            .unwrap_or_else(|_| panic!("Unexpected router failure: {error:#}"))
            .parse()
            .unwrap();
        assert_eq!(router.state.offset, Some(expected), "{error:#}");
        assert!(
            !rejected_offsets.contains(&expected),
            "Repeated router failure: {error:#}"
        );
        rejected_offsets.push(expected);
    }
    let agents = router.call("list_agents", json!({})).unwrap();
    let history = router.call("list_history", json!({})).unwrap();
    let topics: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| {
            json!({
                "conversation_key": topic.conversation_key,
                "process_key": topic.process_key,
                "destination": topic.destination,
                "name": topic.name,
                "deleted": topic.deleted,
                "pending": topic.pending.is_some(),
                "rename_pending": topic.rename.is_some(),
            })
        })
        .collect();
    // Probe only the explicitly selected fixture process. Never put task text in
    // the disk status/checkpoint: Python needs only status order and a fingerprint.
    let todo_probe = owned.join("todo-probe-id");
    let todos = if todo_probe.exists() {
        use std::hash::{Hash, Hasher};
        let id = fs::read_to_string(todo_probe).unwrap();
        let reply = router.call("read_agent_todos", json!({"id": id})).unwrap();
        assert_eq!(reply["id"], id);
        assert_eq!(reply["supported"], true);
        let mut fingerprint = std::collections::hash_map::DefaultHasher::new();
        reply["todos"].to_string().hash(&mut fingerprint);
        let statuses: Vec<_> = reply["todos"]["phases"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|phase| phase["items"].as_array().unwrap())
            .map(|item| item["status"].clone())
            .collect();
        json!({"present": !reply["todos"].is_null(), "statuses": statuses,
            "fingerprint": format!("{:016x}", fingerprint.finish())})
    } else {
        Value::Null
    };
    let status = json!({"router_pid": std::process::id(), "agents": agents["agents"], "history": history["entries"],
        "topics": topics, "offset": router.state.offset, "rejected_offsets": rejected_offsets, "todos": todos,
        "tick_ms": tick_ms, "transcription": router.transcriber.is_some()});
    fs::write(
        owned.join("status.next"),
        serde_json::to_vec(&status).unwrap(),
    )
    .unwrap();
    fs::rename(owned.join("status.next"), owned.join("status.json")).unwrap();
}

#[test]
#[ignore = "requires parent-owned real OMP and loopback Telegram fixtures"]
fn telegram_owned_master_reset_smoke() {
    let worker = std::env::var("VENDETTA_WORKER_RESET_SMOKE").as_deref() == Ok("1");
    let (owned, mut router) = owned_router(!worker);
    let finish = if worker {
        "worker-reset-finish"
    } else {
        "master-reset-finish"
    };
    let before = router.discover().unwrap();
    assert_eq!(before.len(), 1);
    // The worker marks it the Master; the worker smoke's router has none.
    assert!(before[0].master);
    assert_eq!(before[0].project, vendetta_protocol::CHATS);
    assert_eq!(before[0].provider, "omp");
    let deadline = Instant::now() + Duration::from_secs(150);
    let mut rejected_offsets = Vec::new();
    while !owned.join(finish).exists() {
        assert!(
            Instant::now() < deadline,
            "Python conversation reset driver timed out"
        );
        tick_status(&mut router, &owned, &mut rejected_offsets);
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = router.discover().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].process_key, before[0].process_key);
    assert_ne!(after[0].session_id, before[0].session_id);
    assert!(rejected_offsets.is_empty());
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .filter(|topic| !topic.deleted)
            .count(),
        1
    );
    println!("PASS native conversation reset retains one exact process and one Telegram topic");
}

#[test]
#[ignore = "requires parent-owned real OMP and loopback Telegram fixtures"]
fn telegram_owned_session_wizard_smoke() {
    let (owned, mut router) = owned_router(true);
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut rejected_offsets = Vec::new();
    while !owned.join("wizard-finish").exists() {
        assert!(
            Instant::now() < deadline,
            "Python session wizard driver timed out"
        );
        let expire = owned.join("expire-wizard");
        if expire.exists() {
            router
                .session_wizard
                .as_mut()
                .expect("Owned wizard must be open")
                .expires = Instant::now();
            fs::remove_file(expire).unwrap();
        }
        tick_status(&mut router, &owned, &mut rejected_offsets);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(rejected_offsets.is_empty());
    println!("PASS native Telegram session wizard preserves exact conversations");
}

#[test]
#[ignore = "requires tests/tmux_idle_timeout.py owned OMP and loopback Telegram"]
fn telegram_owned_idle_timeout_smoke() {
    let (owned, mut router) = owned_router(true);
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut rejected_offsets = Vec::new();
    let timeout_secs = std::env::var("VENDETTA_IDLE_SMOKE_TIMEOUT_SECS")
        .unwrap()
        .parse()
        .unwrap();
    while !owned.join("idle-finish").exists() {
        assert!(Instant::now() < deadline, "Idle timeout driver timed out");
        router.configure_idle_timeout(crate::IdleTimeoutSettings {
            enabled: owned.join("idle-enabled").exists(),
            timeout_secs,
        });
        if owned.join("expire-pending-delivery").exists() {
            router
                .expire_pending_deliveries(chrono::Utc::now().timestamp_millis() + 900_001)
                .unwrap();
            fs::remove_file(owned.join("expire-pending-delivery")).unwrap();
        }
        tick_status(&mut router, &owned, &mut rejected_offsets);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(rejected_offsets.is_empty());
    println!("PASS owned idle-timeout router loop and guarded Telegram delivery");
}
