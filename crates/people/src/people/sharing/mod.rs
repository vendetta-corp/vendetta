//! What the admin gives people and projects (docs/dev/plans/sharing.md): the
//! sharing store, its resolver, and the overview the apps draw People from.

pub mod address;
pub mod catalog;
pub mod cli;
mod methods;
pub mod overview;
pub mod reported;
pub mod resolve;
pub mod store;

pub use methods::admin_projects;
#[allow(unused_imports)]
pub use resolve::{Resolved, Source, gets, resolve};
#[allow(unused_imports)]
pub use store::{Entry, Store, To, What};

use crate::people::handle::Handle;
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
pub fn admin_state() -> std::path::PathBuf {
    vendetta_protocol::state_directory()
}

/// What this worker runs, as `hello` answers it.
pub fn build_info() -> vendetta_protocol::BuildInfo {
    vendetta_protocol::BuildInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        revision: crate::people::sandboxes::cli::REVISION.map(str::to_owned),
        build: build().into(),
    }
}

/// This executable's build: a hash of the file it runs from, read once.
pub fn build() -> &'static str {
    vendetta_instance::instance_local! {
        static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    }
    BUILD.get_or_init(|| build_of(&crate::people::admin::jobs::own_program()))
}

/// The installed `vendetta`'s build, which `people update` puts people on:
/// [`build`] until an install replaces this executable, then the new file's,
/// read again only when it changes. A person on another one is `outdated`.
pub(crate) fn installed_build() -> String {
    match (
        std::env::current_exe(),
        crate::people::sandboxes::cli::installed_exe(),
    ) {
        (Ok(running), Ok(installed)) if running != installed => build_at(&installed),
        _ => build().to_owned(),
    }
}

/// The build of the file at `path`, hashed again only when its size or
/// modification time changes.
fn build_at(path: &std::path::Path) -> String {
    type Cached = Option<(std::path::PathBuf, (u64, i64, i64), String)>;
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    }
    let Ok(key) = crate::people::sandboxes::cli::binary_key(path) else {
        return String::new();
    };
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_path, cached, build)) = cache.as_ref()
        && cached_path == path
        && *cached == key
    {
        return build.clone();
    }
    let build = build_of(path);
    *cache = Some((path.to_owned(), key, build.clone()));
    build
}

/// The build of the executable at `path`, as [`build`] reads its own; empty
/// when it cannot be read.
pub fn build_of(path: &std::path::Path) -> String {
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
pub fn watch(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    if vendetta_base::settings::person::is_person() {
        return;
    }
    let _ = vendetta_instance::Builder::new()
        .name("sharing-watch".into())
        .spawn(move || {
            let mut last = store::read(&admin_state()).ok();
            loop {
                std::thread::sleep(vendetta_protocol::timer(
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
pub fn route(control: &mut dyn Handle, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    anyhow::ensure!(
        vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_none(),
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

    #[test]
    fn an_installed_binary_is_hashed_again_once_replaced() {
        let install = tempfile::tempdir().unwrap();
        let path = install.path().join("vendetta");
        std::fs::write(&path, b"first").unwrap();
        let first = super::build_at(&path);
        assert_eq!(first, super::build_of(&path));
        // An install writes a new file over it: what a running worker
        // compares people with follows.
        std::fs::write(&path, b"second build").unwrap();
        let second = super::build_at(&path);
        assert_ne!(first, second);
        assert_eq!(second, super::build_of(&path));
    }
}
