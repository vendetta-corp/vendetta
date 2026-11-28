//! Synced credentials as a worker answers them (docs/protocol.md,
//! "Synced credentials"): the owner's only. A value crosses here only into
//! the sealing call, never into an answer, a log, or an error.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) const METHODS: &[Method] = &[
    ("credential_sync", credential_sync),
    ("credential_approve", credential_approve),
    ("credential_list", credential_list),
    ("credential_forget", credential_forget),
];

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Sync {
    name: String,
    /// The value, base64.
    value: String,
    /// The `refresh:NAME` epoch to push under, when not the one held here.
    #[serde(default)]
    epoch: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Approve {
    name: String,
    worker: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

fn credential_sync(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let sync: Sync = serde_json::from_value(arguments)?;
    let value = zeroize::Zeroizing::new(
        STANDARD
            .decode(sync.value.as_bytes())
            .map_err(|_| anyhow::anyhow!("The value is not base64"))?,
    );
    crate::worker::credentials::sync(&sync.name, &value, sync.epoch)
}

fn credential_approve(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let approve: Approve = serde_json::from_value(arguments)?;
    crate::worker::credentials::approve(&approve.name, &approve.worker)
}

fn credential_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let _: serde_json::Map<String, Value> = serde_json::from_value(arguments)?;
    crate::worker::credentials::list()
}

fn credential_forget(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let named: Named = serde_json::from_value(arguments)?;
    crate::worker::credentials::forget(&named.name)
}
