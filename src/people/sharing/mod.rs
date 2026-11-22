//! What the admin gives people and projects (docs/dev/plans/sharing.md): the
//! sharing store, its resolver, and the overview the apps draw People from.

pub(crate) mod address;
pub(crate) mod catalog;
mod methods;
pub(crate) mod overview;
pub(crate) mod reload;
pub(crate) mod resolve;
pub(crate) mod store;

#[allow(unused_imports)]
pub(crate) use resolve::{Resolved, Source, gets, resolve};
#[allow(unused_imports)]
pub(crate) use store::{Entry, Store, To, What};

use crate::control::methods::Control;
use anyhow::Result;
use serde_json::Value;

const METHODS: &[&str] = &[
    "people_overview",
    "sharing_set",
    "sharing_sources",
    "sharing_search",
];

/// The admin's state directory, where the store is: this worker's own on
/// the admin's side.
pub(crate) fn admin_state() -> std::path::PathBuf {
    vendetta_protocol::state_directory()
}

/// This executable's build: a hash of the file it runs from, read once. A
/// person whose worker's differs from the admin's is `outdated`.
pub(crate) fn build() -> &'static str {
    static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BUILD.get_or_init(|| {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut hasher = Sha256::new();
        let Ok(mut file) = std::fs::File::open("/proc/self/exe") else {
            return String::new();
        };
        let mut buffer = vec![0; 1 << 20];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => hasher.update(&buffer[..read]),
                Err(_) => return String::new(),
            }
        }
        hasher
            .finalize()
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    })
}

/// Routes one call, or `None` for the rest of the worker.
pub(crate) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    anyhow::ensure!(
        std::env::var_os(crate::people::machines::INSIDE_ENV).is_none(),
        "machine_unsupported: {name} is the host's, never a machine's"
    );
    if name != "people_overview" {
        crate::people::admin::require_admin(name)?;
    }
    match name {
        "sharing_set" => methods::set(control, args),
        "sharing_sources" => methods::sources(args),
        "sharing_search" => methods::search(control, args),
        _ => overview::route(control, name, args),
    }
    .map(Some)
}
