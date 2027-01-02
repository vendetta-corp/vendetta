//! Synced credentials as a worker answers them (docs/protocol.md,
//! "Synced credentials"): the owner's only. A value crosses here only into
//! the sealing call, never into an answer, a log, or an error.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_protocol::rpc::people::{
    CredentialApprove, CredentialForget, CredentialList, CredentialSync,
};

pub(super) const METHODS: &[Method] = &[
    ("credential_sync", credential_sync),
    ("credential_approve", credential_approve),
    ("credential_list", credential_list),
    ("credential_forget", credential_forget),
];

fn credential_sync(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let sync: CredentialSync = serde_json::from_value(arguments)?;
    let value = zeroize::Zeroizing::new(
        STANDARD
            .decode(sync.value.as_bytes())
            .map_err(|_| anyhow::anyhow!("The value is not base64"))?,
    );
    use crate::worker::credentials::Under;
    let under = sync.epoch.map_or(Under::Held, Under::Epoch);
    Ok(serde_json::to_value(crate::worker::credentials::sync(
        &sync.name, &value, under,
    )?)?)
}

fn credential_approve(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let approve: CredentialApprove = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::worker::credentials::approve(
        &approve.name,
        &approve.worker,
    )?)?)
}

fn credential_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let CredentialList {} = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::worker::credentials::list()?)?)
}

fn credential_forget(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let forget: CredentialForget = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::worker::credentials::forget(
        &forget.name,
    )?)?)
}
