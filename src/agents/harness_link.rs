//! The harnesses as the worker calls them: each built-in one in this process
//! ([`HarnessLink::Local`]), each a plugin serves over its socket
//! ([`HarnessLink::Remote`]), through the same calls ([`Harness`]).
//!
//! A call may wait on another process, so none is made on the scan thread or
//! inside a watched loop's iteration: those threads call
//! [`forbid_calls_on_this_thread`], and a call there fails a debug build.
//! Built with `harness-loopback`, the worker serves its built-in harnesses on
//! sockets of its own and calls them as it calls a plugin's, which tests and
//! `tests/server_bench.py --harness-remote` use to measure the socket's cost.

use anyhow::{Result, bail};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock},
};
use vendetta_harness::{Harness, rpc::Remote};
use vendetta_provider::served::Served;

pub(crate) enum HarnessLink {
    Local(&'static Served),
    Remote(Arc<Remote>),
}

impl HarnessLink {
    pub(crate) fn get(&self) -> &dyn Harness {
        debug_assert!(
            !FORBIDDEN.get(),
            "A harness call on a thread that must not wait on one"
        );
        match self {
            Self::Local(served) => *served,
            Self::Remote(remote) => remote.as_ref(),
        }
    }
}

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// This thread scans or runs a watched loop: no harness call may run on it.
pub(crate) fn forbid_calls_on_this_thread() {
    FORBIDDEN.set(true);
}

/// Each built-in harness, answered in this process.
static BUILT_IN: LazyLock<Vec<Served>> = LazyLock::new(|| {
    super::providers::registry::all()
        .iter()
        .map(|harness| Served::new(harness.plugin))
        .collect()
});

/// Harness `id` as the worker calls it; `harness_unavailable` while the
/// plugin that serves it is not running.
pub(crate) fn link(id: &str) -> Result<HarnessLink> {
    if let Some(index) = super::providers::registry::all()
        .iter()
        .position(|harness| harness.declaration.id == id)
    {
        #[cfg(feature = "harness-loopback")]
        return Ok(HarnessLink::Remote(loopback::remote(index)?));
        #[cfg(not(feature = "harness-loopback"))]
        return Ok(HarnessLink::Local(&BUILT_IN[index]));
    }
    match super::harness_plugins::remote(id) {
        Some(remote) => Ok(HarnessLink::Remote(remote?)),
        None => bail!("Unknown harness: {id}"),
    }
}

#[cfg(feature = "harness-loopback")]
mod loopback {
    use super::*;
    use std::sync::Mutex;

    /// Each built-in harness served on a socket of this process, reached as
    /// a plugin's is.
    static SERVED: Mutex<Vec<Option<Arc<Remote>>>> = Mutex::new(Vec::new());

    pub(super) fn remote(index: usize) -> Result<Arc<Remote>> {
        let mut served = SERVED.lock().unwrap();
        if served.len() <= index {
            served.resize(index + 1, None);
        }
        if let Some(remote) = &served[index] {
            return Ok(remote.clone());
        }
        let harness = super::super::providers::registry::all()[index].plugin;
        let id = harness.declaration().id;
        let directory =
            std::env::temp_dir().join(format!("vendetta-loopback-{}", std::process::id()));
        let path = directory.join(format!("{id}.sock"));
        vendetta_harness::rpc::serve_at(&path, Arc::new(Served::new(harness)), std::process::id())?;
        let pid = std::process::id();
        let remote = Arc::new(Remote::connect(
            &path,
            id,
            pid,
            vendetta_protocol::process::process_start(pid),
        )?);
        served[index] = Some(remote.clone());
        Ok(remote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_harnesses_answer_in_process_or_over_loopback_as_built() {
        let link = link("codex").unwrap();
        assert_eq!(
            matches!(link, HarnessLink::Remote(_)),
            cfg!(feature = "harness-loopback")
        );
        assert_eq!(link.get().hello().unwrap().id, "codex");
        assert!(link_error("no-such-harness").starts_with("Unknown harness"));
    }

    fn link_error(id: &str) -> String {
        match link(id) {
            Ok(_) => panic!("{id} is linked"),
            Err(error) => format!("{error:#}"),
        }
    }
}
