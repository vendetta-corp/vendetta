//! The synced credentials kept sealed to this worker
//! (docs/dev/coordinator.md, "Sealed credentials"), in `coordinator/credentials/`.

use anyhow::{Context, Result};
use vendetta_secrets::sealed::{Kept, Sealed};

/// The sealed copies kept here.
pub(crate) fn records() -> Kept {
    Kept::new(vendetta_protocol::state_directory().join("coordinator/credentials"))
}

/// The sealed copy kept here of `name`, if any.
pub(crate) fn kept(name: &str) -> Option<Sealed> {
    records().get(name).ok().flatten()
}

/// The copy kept here of `name` when it is sealed to this worker's id now.
/// One sealed to another id, of an earlier enrollment or another
/// coordinator, says nothing of this one's versions and opens nothing: a
/// worker joining a fresh coordinator gets a new id and takes its version 1.
pub(crate) fn mine(name: &str) -> Option<Sealed> {
    let me = me().ok()?;
    kept(name).filter(|sealed| sealed.keys.contains_key(&me))
}

pub(crate) fn me() -> Result<String> {
    crate::base::enrollment::worker_id()
        .context("coordinator_off: this worker has joined no coordinator")
}

/// The synced credentials sealed to this worker, by name.
pub fn held() -> Vec<String> {
    let Ok(me) = me() else {
        return Vec::new();
    };
    records()
        .all()
        .into_iter()
        .filter(|sealed| sealed.keys.contains_key(&me))
        .map(|sealed| sealed.name)
        .collect()
}

/// The value of synced credential `name`, opened here; `None` when it is not
/// synced to this worker. For the worker's providers and the Claude proxy only.
pub fn value(name: &str) -> Result<Option<Vec<u8>>> {
    let Some(sealed) = mine(name) else {
        return Ok(None);
    };
    Ok(Some(
        sealed.open(&me()?, &crate::base::identity::seal_secret()?)?,
    ))
}
