//! Routing between Vendetta's agents and one chat platform: the router, its
//! checkpoints, and what it asks of the platform (`Transport`). The chat
//! plugins (Telegram, Discord, the app) each run it over their own transport.

pub mod app_wire;
pub mod backend;
mod effects;
pub mod inbox;
pub mod marks;
pub mod photo_cache;
pub mod plugin;
pub mod questions;
pub mod references;
pub mod replies;
pub mod router;
pub mod run;
pub mod service;
pub mod spoken;
#[cfg(feature = "testing")]
pub mod testing;
mod trace;
pub use effects::Effects;
mod transport;
pub use transport::*;

/// A product timer, changed for an owned test by `VENDETTA_TEST_<NAME>_MS`, which only
/// tests set; `real` otherwise.
/// `VENDETTA_TEST_{name}_MS` in a test, else `real`.
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    std::env::var(format!("VENDETTA_TEST_{name}_MS"))
        .ok()
        .and_then(|millis| millis.parse::<u64>().ok())
        .map_or(real, std::time::Duration::from_millis)
}
