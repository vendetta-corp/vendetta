//! Routing between Vendetta's agents and one chat platform: the router, its
//! checkpoints, and what it asks of the platform (`Transport`). The chat
//! plugins (Telegram, Discord, the app) each run it over their own transport.

pub mod app_wire;
pub mod backend;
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
mod transport;
pub use transport::*;
