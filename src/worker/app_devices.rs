//! The coordinator's paired app devices on this worker (docs/dev/coordinator-apps.md,
//! "Relay"): while linked, the coordinator owns them and copies them here,
//! token digests and push tokens with them, so a device paired once with the
//! coordinator works directly on this worker. The copy replaces this
//! worker's devices under the app plugin's own lock; a pairing pending here
//! is kept.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const FILE: &str = "app-devices.json";
const LOCK: &str = "app-devices.lock";
/// The app plugin's own bounds.
const MAX_DEVICES: usize = 16;

/// Takes the coordinator's `devices`.
pub(crate) fn copy(devices: &Value) -> Result<()> {
    let list = devices.as_array().map(Vec::as_slice).unwrap_or_default();
    ensure!(
        list.len() <= MAX_DEVICES && list.iter().all(|device| device["token_sha256"].is_string()),
        "Not a list of paired devices"
    );
    let directory = vendetta_protocol::notifications_directory();
    vendetta_protocol::private_state_directory(&directory)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let _lock = loop {
        if let Some(lock) = vendetta_protocol::lock_state_file(&directory, LOCK)? {
            break lock;
        }
        ensure!(Instant::now() < deadline, "App device registry is busy");
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut file: Value = std::fs::read(directory.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if file["devices"] == *devices {
        return Ok(());
    }
    file["devices"] = devices.clone();
    vendetta_protocol::write_state(
        &directory,
        FILE,
        "app-devices.json.tmp",
        &serde_json::to_vec_pretty(&file)?,
    )
}
