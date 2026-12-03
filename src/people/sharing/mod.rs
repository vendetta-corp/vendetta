//! What the admin gives people and projects (docs/dev/plans/sharing.md): the
//! sharing store, its resolver, and the overview the apps draw People from.

pub(crate) mod address;
pub(crate) mod catalog;
pub mod cli;
mod methods;
pub(crate) mod overview;
pub(crate) mod resolve;
pub(crate) mod store;

pub(crate) use methods::admin_projects;
#[allow(unused_imports)]
pub(crate) use resolve::{Resolved, Source, gets, resolve};
#[allow(unused_imports)]
pub(crate) use store::{Entry, Login, Store, To, What};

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

/// What this worker runs, as `hello` answers it.
pub(crate) fn build_info() -> vendetta_protocol::BuildInfo {
    vendetta_protocol::BuildInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        revision: crate::people::sandboxes::cli::REVISION.map(str::to_owned),
        build: build().into(),
    }
}

/// This executable's build: a hash of the file it runs from, read once. A
/// person whose worker's differs from the admin's is `outdated`.
pub(crate) fn build() -> &'static str {
    static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BUILD.get_or_init(|| build_of(&crate::people::admin::jobs::own_program()))
}

/// The build of the executable at `path`, as [`build`] reads its own; empty
/// when it cannot be read.
pub(crate) fn build_of(path: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut hasher = Sha256::new();
    let Ok(mut file) = std::fs::File::open(path) else {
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
}

/// Watches the store every 2 s and publishes `sharing`, and the proxies'
/// targets, when it changed, whoever wrote it.
pub(crate) fn watch(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    if crate::people::person::is_person() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("sharing-watch".into())
        .spawn(move || {
            let mut last = store::read(&admin_state()).ok();
            loop {
                std::thread::sleep(crate::worker::timer(
                    "SHARING_WATCH",
                    std::time::Duration::from_secs(2),
                ));
                let now = store::read(&admin_state()).ok();
                if now != last {
                    publish(&vendetta_protocol::Event::Sharing);
                    publish(&vendetta_protocol::Event::ProxyTargets);
                    last = now;
                }
            }
        });
}

/// Routes one call, or `None` for the rest of the worker.
pub(crate) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    anyhow::ensure!(
        std::env::var_os(crate::people::sandboxes::INSIDE_ENV).is_none(),
        "sandbox_unsupported: {name} is the host's, never a sandbox's"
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

#[cfg(test)]
mod build_tests {
    #[test]
    fn this_build_hashes_its_own_program() {
        assert_eq!(super::build().len(), 16, "{:?}", super::build());
    }
}
