//! The worker's control socket (`server`), the methods it serves (`methods`),
//! and who the owner is among its callers (`owner`).

pub(crate) mod methods;
pub(crate) mod owner;
pub(crate) mod server;
