//! The router over this plugin's own transports: the app, Discord's status
//! cards, Telegram's adapter, and the plugin's settings. The harness is the
//! router crate's.

#[allow(unused_imports)]
use anyhow::{Context, Result, bail, ensure};
#[allow(unused_imports)]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
#[allow(unused_imports)]
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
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
use tempfile::TempDir;
use vendetta_chat_router::router::harness::*;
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
use vendetta_protocol::{Deletion, DeletionState, Provider};

mod app_chats;
mod app_transport;
mod platforms;
mod status_cards;

fn app_fixture(state: &str) -> (TempDir, Arc<Mutex<Harness>>, Arc<crate::app::Hub>, Router) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Arc::new(Mutex::new(Harness {
        agents: vec![agent(state)],
        ..Harness::default()
    }));
    let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let transport = Box::new(crate::app::App::with_hub(hub.clone(), stop.clone()));
    let router = open_with(
        directory.path().join("state.json"),
        harness.clone(),
        "",
        stop,
        transport,
    );
    (directory, harness, hub, router)
}

fn app_topic(hub: &crate::app::Hub) -> Value {
    let snapshot = hub.lock().snapshot_json();
    let topics = snapshot["topics"].as_array().unwrap();
    assert_eq!(topics.len(), 1, "{snapshot}");
    topics[0].clone()
}

fn app_messages(hub: &crate::app::Hub) -> Vec<Value> {
    let state = hub.lock();
    let mut messages: Vec<Value> = state
        .messages
        .values()
        .flatten()
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
    messages.sort_by_key(|message| message["id"].as_str().unwrap().parse::<u64>().unwrap());
    messages
}

/// Discord's status cards and dashboard, which these tests read.
fn discord_drawing() -> Arc<dyn vendetta_chat_router::StatusDrawing> {
    Arc::new(crate::presentation::Drawing)
}
