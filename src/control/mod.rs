//! The worker's control socket (`server`), the methods it serves (`methods`),
//! who the owner is among its callers (`owner`), and the commands asked again
//! under their request ID (`requests`).

pub(crate) mod delegated;
pub(crate) mod delegated_cli;
pub(crate) mod load;
pub(crate) mod methods;
pub(crate) mod owner_run;
pub(crate) mod requests;
pub(crate) mod server;
