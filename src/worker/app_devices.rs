//! Paired app devices across the fleet (docs/dev/coordinator-apps.md,
//! "Devices"). A linked worker tells the coordinator its own devices
//! ([`own`]); the coordinator adopts the Master's worker's into its app, and
//! sends every worker its list and the devices revoked through it, which a
//! worker merges into its own ([`take`]). A merge never drops a device the
//! other side never saw: only a revoked one goes. Of one device both sides
//! hold, the one seen later wins. The app plugin's lock is taken for every
//! change, and a pairing pending here is kept.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "app-devices.json";
const LOCK: &str = "app-devices.lock";
/// The app plugin's web push key, which browsers' subscriptions are bound to.
pub(crate) const WEB_PUSH_KEY: &str = "web-push.json";
/// The app plugin's own bounds.
const MAX_DEVICES: usize = 16;

/// How a merge treats what it is given.
#[derive(Clone, Copy)]
pub(crate) struct Merge {
    /// Devices this side has never seen join it.
    pub add: bool,
    /// Of one device seen at the same time on both sides, the given one wins.
    pub ties: bool,
}

/// The digest that names a device across the fleet.
fn digest(device: &Value) -> Option<&str> {
    device["token_sha256"].as_str()
}

/// Merges `given` into `local`: revoked devices go, the given ones join
/// (with `merge.add`) or replace one seen earlier, nothing else is dropped.
/// Says whether `local` changed.
pub(crate) fn merged(
    local: &mut Vec<Value>,
    given: &[Value],
    revoked: &HashSet<&str>,
    merge: Merge,
) -> bool {
    let before = local.clone();
    local.retain(|device| digest(device).is_none_or(|digest| !revoked.contains(digest)));
    for device in given {
        let (Some(token), Some(id)) = (digest(device), device["id"].as_str()) else {
            continue;
        };
        if revoked.contains(token) {
            continue;
        }
        let seen = |device: &Value| device["last_seen_ms"].as_i64().unwrap_or(0);
        match local.iter().position(|known| digest(known) == Some(token)) {
            Some(at) => {
                let known = &mut local[at];
                let later =
                    seen(device) > seen(known) || (merge.ties && seen(device) == seen(known));
                if later && known != device {
                    *known = device.clone();
                }
            }
            None if merge.add
                && local.len() < MAX_DEVICES
                && !local.iter().any(|known| known["id"].as_str() == Some(id)) =>
            {
                local.push(device.clone());
            }
            None => {}
        }
    }
    *local != before
}

/// Merges `given` into the app's devices in `directory`, under its lock.
/// Says whether they changed.
pub(crate) fn merge_into(
    directory: &Path,
    given: &[Value],
    revoked: &[String],
    merge: Merge,
) -> Result<bool> {
    ensure!(
        given.len() <= MAX_DEVICES && given.iter().all(|device| digest(device).is_some()),
        "Not a list of paired devices"
    );
    vendetta_protocol::private_state_directory(directory)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let _lock = loop {
        if let Some(lock) = vendetta_protocol::lock_state_file(directory, LOCK)? {
            break lock;
        }
        ensure!(Instant::now() < deadline, "App device registry is busy");
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut file = read(directory);
    let mut devices = file["devices"].as_array().cloned().unwrap_or_default();
    let revoked: HashSet<&str> = revoked.iter().map(String::as_str).collect();
    if !merged(&mut devices, given, &revoked, merge) {
        return Ok(false);
    }
    file["devices"] = Value::Array(devices);
    vendetta_protocol::write_state(
        directory,
        FILE,
        "app-devices.json.tmp",
        &serde_json::to_vec_pretty(&file)?,
    )?;
    Ok(true)
}

fn read(directory: &Path) -> Value {
    std::fs::read(directory.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// The paired devices in `directory`, never a pending pairing.
pub(crate) fn paired_in(directory: &Path) -> Option<Vec<Value>> {
    directory.join(FILE).exists().then(|| {
        read(directory)["devices"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    })
}

/// When the devices in `directory` last changed.
pub(crate) fn stamp(directory: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(directory.join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Takes the coordinator's devices and the ones revoked through it.
pub(crate) fn take(devices: &Value, revoked: &[String]) -> Result<()> {
    let given = devices.as_array().map(Vec::as_slice).unwrap_or_default();
    merge_into(
        &vendetta_protocol::notifications_directory(),
        given,
        revoked,
        Merge {
            add: true,
            ties: false,
        },
    )?;
    Ok(())
}

/// This worker's own paired devices, and its app's web push key, to tell
/// the coordinator; none while its app never paired one.
pub(crate) fn own() -> Option<(Vec<Value>, Option<Value>)> {
    let directory = vendetta_protocol::notifications_directory();
    let devices = paired_in(&directory)?;
    let key = std::fs::read(directory.join(WEB_PUSH_KEY))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Some((devices, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, token: &str, seen: i64) -> Value {
        json!({"id": id, "name": id, "token_sha256": token, "created_ms": 1, "last_seen_ms": seen})
    }

    const TAKE: Merge = Merge {
        add: true,
        ties: false,
    };

    #[test]
    fn a_merge_keeps_what_the_other_side_never_saw_and_drops_only_the_revoked() {
        let mut local = vec![device("phone", "p", 5), device("web", "w", 5)];
        let given = [device("later", "l", 7)];
        assert!(merged(&mut local, &given, &HashSet::new(), TAKE));
        let ids: Vec<_> = local.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["phone", "web", "later"]);
        assert!(merged(&mut local, &[], &HashSet::from(["w"]), TAKE));
        let ids: Vec<_> = local.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["phone", "later"]);
        // A revoked device given again stays out.
        assert!(!merged(
            &mut local,
            &[device("web", "w", 9)],
            &HashSet::from(["w"]),
            TAKE
        ));
    }

    #[test]
    fn of_one_device_the_one_seen_later_wins_and_ties_only_when_asked() {
        let mut local = vec![device("phone", "p", 5)];
        let mut fresher = device("phone", "p", 5);
        fresher["push"] = json!({"token": "new"});
        assert!(!merged(
            &mut local,
            &[fresher.clone()],
            &HashSet::new(),
            TAKE
        ));
        let ties = Merge {
            add: true,
            ties: true,
        };
        assert!(merged(
            &mut local,
            &[fresher.clone()],
            &HashSet::new(),
            ties
        ));
        assert_eq!(local[0]["push"]["token"], "new");
        assert!(!merged(
            &mut local,
            &[device("phone", "p", 4)],
            &HashSet::new(),
            ties
        ));
        assert!(merged(
            &mut local,
            &[device("phone", "p", 6)],
            &HashSet::new(),
            TAKE
        ));
    }

    #[test]
    fn unknown_devices_join_only_when_asked_and_never_on_a_taken_id() {
        let mut local = vec![device("phone", "p", 5)];
        let only = Merge {
            add: false,
            ties: true,
        };
        assert!(!merged(
            &mut local,
            &[device("other", "o", 5)],
            &HashSet::new(),
            only
        ));
        assert!(!merged(
            &mut local,
            &[device("phone", "x", 5)],
            &HashSet::new(),
            TAKE
        ));
        assert_eq!(local.len(), 1);
    }
}
