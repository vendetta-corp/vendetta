//! Workflows (docs/workflows.md, docs/dev/workflows.md): instructions per
//! role and team settings from a repository folder, installed as plugins
//! are, applied everywhere or to chosen projects, stacked in order.

pub mod assigned;
pub mod cli;
pub mod host;
pub mod launch;
pub mod manifest;
pub mod page;
pub mod resolve;
pub mod store;

pub use crate::base::settings::workflows::{Configured, MAX_ADD, check};
pub use resolve::configure;
