//! Plugins that run only while something asks for them
//! ([`crate::Manifest::on_demand`]): each ask starts one that is not running,
//! and it stops once nothing asked for it for [`IDLE`].

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// How long an on-demand plugin keeps running with nothing asking for it.
const IDLE: Duration = Duration::from_secs(10 * 60);

vendetta_instance::instance_local! {
    /// When each plugin was last asked for.
    static ASKED: Mutex<HashMap<String, Instant>> = Mutex::new(HashMap::new());
}

/// [`IDLE`], shortened for an owned test worker by `VENDETTA_TEST_PLUGIN_IDLE_MS`.
pub(crate) fn idle() -> Duration {
    vendetta_instance::instance_local! {
        static SET: OnceLock<Duration> = OnceLock::new();
    }
    *SET.get_or_init(|| vendetta_protocol::deadline("PLUGIN_IDLE", IDLE))
}

/// Plugin `name` is wanted now: an on-demand plugin starts if it is not
/// running, and runs at least [`IDLE`] more. Any other ignores it.
pub fn demand(name: &str) {
    ASKED
        .lock()
        .unwrap()
        .insert(name.to_owned(), Instant::now());
}

/// Whether plugin `name` was asked for within [`IDLE`].
pub(crate) fn wanted(name: &str) -> bool {
    ASKED
        .lock()
        .unwrap()
        .get(name)
        .is_some_and(|asked| asked.elapsed() < idle())
}
