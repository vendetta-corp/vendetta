//! Paired app devices. Only SHA-256 digests of pairing codes and device tokens
//! are stored; the plaintext token is shown to the device exactly once.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FILE: &str = "app-devices.json";
const LOCK: &str = "app-devices.lock";
const MAX_DEVICES: usize = 16;
const MAX_BYTES: u64 = 256 * 1024;
pub(crate) const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
/// Wrong codes allowed before the pending pairing is discarded.
const PAIRING_ATTEMPTS: u32 = 5;
/// Unambiguous uppercase alphabet for codes typed by hand.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Devices {
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<Pairing>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Device {
    pub id: String,
    pub name: String,
    pub token_sha256: String,
    pub created_ms: i64,
    #[serde(default)]
    pub last_seen_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushToken>,
    /// A browser's Web Push subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_push: Option<crate::web_push::Subscription>,
    /// Live Activity tokens, from the app's `live` frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveTokens>,
}

/// A device's push-to-start token and the activities it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LiveTokens {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(default)]
    pub activities: Vec<LiveInstance>,
    /// The device's switch for the status activity.
    #[serde(default = "on")]
    pub status: bool,
}

fn on() -> bool {
    true
}

impl Default for LiveTokens {
    fn default() -> Self {
        Self {
            start: None,
            activities: Vec::new(),
            status: true,
        }
    }
}

/// One activity on the device: `key` is its id and when it started,
/// `ID@MS`, as its attributes carry it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LiveInstance {
    pub key: String,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl LiveInstance {
    /// The worker's activity id (`status` for the status activity).
    pub(crate) fn id(&self) -> &str {
        self.key.rsplit_once('@').map_or(&self.key, |(id, _)| id)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushToken {
    /// Hex APNs device token.
    pub token: String,
    pub sandbox: bool,
    /// The app's bundle identifier, the APNs topic it is pushed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pairing {
    pub code_sha256: String,
    pub expires_ms: i64,
    #[serde(default)]
    pub failures: u32,
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

pub(crate) fn digest(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn random_code() -> Result<String> {
    // 32 symbols divide 256 evenly, so a byte mask is unbiased.
    Ok(random_bytes::<CODE_LEN>()?
        .iter()
        .map(|byte| CODE_ALPHABET[(*byte & 31) as usize] as char)
        .collect())
}

/// Pairing codes are compared after normalizing spacing, dashes, and case.
pub(crate) fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(char::is_control)
}

/// The paired-device registry in the private notification state directory.
#[derive(Clone)]
pub(crate) struct Store {
    directory: PathBuf,
}

impl Store {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.directory.join(FILE)
    }

    fn lock(&self) -> Result<File> {
        vendetta_protocol::private_state_directory(&self.directory)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(lock) = vendetta_protocol::lock_state_file(&self.directory, LOCK)? {
                return Ok(lock);
            }
            ensure!(Instant::now() < deadline, "App device registry is busy");
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn read(&self) -> Result<Devices> {
        let file = match vendetta_protocol::open_state_file(&self.directory, FILE, false) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(Devices::default());
            }
            Err(error) => return Err(error),
        };
        ensure!(
            file.metadata()?.len() <= MAX_BYTES,
            "App device registry is too large"
        );
        let mut raw = Vec::new();
        file.take(MAX_BYTES).read_to_end(&mut raw)?;
        let devices: Devices =
            serde_json::from_slice(&raw).context("Invalid app device registry")?;
        devices.validate()?;
        Ok(devices)
    }

    fn write(&self, devices: &Devices) -> Result<()> {
        devices.validate()?;
        let raw = serde_json::to_vec_pretty(devices)?;
        let temporary = self.directory.join(format!(
            ".app-devices-{}-{}.tmp",
            std::process::id(),
            now_ms()
        ));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            file.write_all(&raw)?;
            file.sync_all()?;
            fs::rename(&temporary, self.path())?;
            File::open(&self.directory)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    /// Apply one locked read-modify-write.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut Devices) -> Result<T>) -> Result<T> {
        let _lock = self.lock()?;
        let mut devices = self.read()?;
        let before = devices.clone();
        let value = change(&mut devices)?;
        if devices != before {
            self.write(&devices)?;
        }
        Ok(value)
    }

    /// Start a single pending pairing, replacing any earlier one.
    pub(crate) fn begin_pairing(&self) -> Result<String> {
        let code = random_code()?;
        self.update(|devices| {
            ensure!(
                devices.devices.len() < MAX_DEVICES,
                "App device limit reached; revoke a device first"
            );
            devices.pairing = Some(Pairing {
                code_sha256: digest(&code),
                expires_ms: now_ms() + PAIRING_TTL.as_millis() as i64,
                failures: 0,
            });
            Ok(())
        })?;
        Ok(code)
    }

    /// Redeem the pending pairing code for a new device token. Any failure
    /// counts toward discarding the pending code.
    pub(crate) fn redeem(&self, code: &str, name: &str) -> Result<(String, String)> {
        let code = normalize_code(code);
        let token = URL_SAFE_NO_PAD.encode(random_bytes::<32>()?);
        let id = URL_SAFE_NO_PAD.encode(random_bytes::<9>()?);
        let outcome = self.update(|devices| {
            let Some(pairing) = devices.pairing.as_mut() else {
                return Ok(Err("No pairing is pending"));
            };
            if pairing.expires_ms <= now_ms() {
                devices.pairing = None;
                return Ok(Err("The pairing code expired"));
            }
            if code.len() != CODE_LEN || digest(&code) != pairing.code_sha256 {
                pairing.failures += 1;
                if pairing.failures >= PAIRING_ATTEMPTS {
                    devices.pairing = None;
                }
                return Ok(Err("Invalid pairing code"));
            }
            ensure!(
                devices.devices.len() < MAX_DEVICES,
                "App device limit reached; revoke a device first"
            );
            let name = if valid_name(name) {
                name.trim()
            } else {
                "iPhone"
            };
            devices.pairing = None;
            devices.devices.push(Device {
                id: id.clone(),
                name: name.into(),
                token_sha256: digest(&token),
                created_ms: now_ms(),
                last_seen_ms: now_ms(),
                push: None,
                web_push: None,
                live: None,
            });
            Ok(Ok(()))
        })?;
        match outcome {
            Ok(()) => Ok((id, token)),
            Err(message) => bail!(message),
        }
    }

    pub(crate) fn revoke(&self, id: &str) -> Result<bool> {
        self.update(|devices| {
            let before = devices.devices.len();
            devices.devices.retain(|device| device.id != id);
            Ok(devices.devices.len() != before)
        })
    }
}

impl Devices {
    fn validate(&self) -> Result<()> {
        ensure!(self.devices.len() <= MAX_DEVICES, "Too many app devices");
        let mut ids = std::collections::HashSet::new();
        for device in &self.devices {
            ensure!(
                !device.id.is_empty()
                    && device.id.len() <= 32
                    && device
                        .id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
                    && ids.insert(&device.id)
                    && valid_name(&device.name)
                    && device.token_sha256.len() == 64
                    && device
                        .token_sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit())
                    && device
                        .push
                        .as_ref()
                        .is_none_or(|push| valid_push_token(&push.token))
                    && device
                        .web_push
                        .as_ref()
                        .is_none_or(|subscription| subscription.valid()),
                "Invalid app device record"
            );
        }
        if let Some(pairing) = &self.pairing {
            ensure!(
                pairing.code_sha256.len() == 64 && pairing.failures < PAIRING_ATTEMPTS,
                "Invalid pending app pairing"
            );
        }
        Ok(())
    }

    /// The device holding this exact token. Comparing fixed-length digests
    /// keeps the token itself out of any variable-time comparison.
    pub(crate) fn authenticate(&self, token: &str) -> Option<&Device> {
        if token.is_empty() || token.len() > 128 {
            return None;
        }
        let presented = digest(token);
        self.devices.iter().find(|device| {
            device
                .token_sha256
                .bytes()
                .zip(presented.bytes())
                .fold(0u8, |acc, (left, right)| acc | (left ^ right))
                == 0
        })
    }
}

pub(crate) fn valid_push_token(token: &str) -> bool {
    (32..=200).contains(&token.len()) && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn store_for(directory: &Path) -> Store {
    Store::new(directory.to_path_buf())
}

/// Offline management of paired app devices.
pub mod pairing {
    use anyhow::Result;
    use serde_json::{Value, json};
    use std::path::Path;

    /// Start a pairing and return its one-time code.
    pub fn begin(directory: &Path) -> Result<String> {
        super::store_for(directory).begin_pairing()
    }

    pub fn ttl_minutes() -> u64 {
        super::PAIRING_TTL.as_secs() / 60
    }

    pub fn devices(directory: &Path) -> Result<Value> {
        let devices = super::store_for(directory).read()?;
        Ok(Value::Array(
            devices
                .devices
                .iter()
                .map(|device| {
                    json!({
                        "id": device.id, "name": device.name, "created_ms": device.created_ms,
                        "last_seen_ms": device.last_seen_ms, "push": device.push.is_some(),
                    })
                })
                .collect(),
        ))
    }

    pub fn revoke(directory: &Path, id: &str) -> Result<bool> {
        super::store_for(directory).revoke(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("notifications");
        fs::create_dir(&state).unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        (dir, Store::new(state))
    }

    #[test]
    fn pairing_issues_one_token_and_stores_only_digests() {
        let (_dir, store) = store();
        let code = store.begin_pairing().unwrap();
        assert_eq!(code.len(), CODE_LEN);
        let spaced = format!("{}-{} ", &code[..10], code[10..].to_lowercase());
        let (id, token) = store.redeem(&spaced, "Owner's iPhone").unwrap();
        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(!raw.contains(&token) && !raw.contains(&code));
        let devices = store.read().unwrap();
        assert_eq!(devices.authenticate(&token).unwrap().id, id);
        assert!(devices.authenticate("other").is_none());
        assert!(devices.pairing.is_none());
        // A redeemed code cannot be reused.
        assert!(store.redeem(&code, "Second").is_err());
        assert_eq!(
            fs::metadata(store.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn wrong_codes_discard_the_pending_pairing() {
        let (_dir, store) = store();
        let code = store.begin_pairing().unwrap();
        for _ in 0..PAIRING_ATTEMPTS {
            assert!(store.redeem("AAAAAAAAAAAAAAAAAAAA", "x").is_err());
        }
        assert!(store.redeem(&code, "x").is_err());
        assert!(store.read().unwrap().pairing.is_none());
    }

    #[test]
    fn expired_codes_are_rejected_and_revocation_removes_access() {
        let (_dir, store) = store();
        let code = store.begin_pairing().unwrap();
        store
            .update(|devices| {
                devices.pairing.as_mut().unwrap().expires_ms = now_ms() - 1;
                Ok(())
            })
            .unwrap();
        assert!(store.redeem(&code, "x").is_err());
        let code = store.begin_pairing().unwrap();
        let (id, token) = store.redeem(&code, "x").unwrap();
        assert!(store.revoke(&id).unwrap());
        assert!(store.read().unwrap().authenticate(&token).is_none());
    }
}
