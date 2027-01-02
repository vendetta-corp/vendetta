//! The store of `local://`: sealed vault files and their key. The
//! `local-secrets` plugin serves it; the coordinator reads its own with
//! [`read`], with no plugin running.

pub mod fault;
pub mod key;
pub mod provider;
pub mod vault;

use std::path::Path;
use vendetta_protocol::secrets::{SecretRef, SecretValue};

/// The value `reference` names in the store at `root`, read as the owner's
/// side reads it. Makes nothing: a store with no key holds nothing.
pub fn read(root: &Path, reference: &SecretRef) -> Result<SecretValue, fault::Fault> {
    if !key::exists(root) {
        return Err(fault::NOT_FOUND);
    }
    // Asked of `systemd-creds` only for a key it sealed.
    let creds = key::Creds(Some("systemd-creds".into()));
    provider::Provider::new(root.to_owned(), creds).value(reference)
}
