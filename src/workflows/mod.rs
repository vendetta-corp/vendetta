//! Workflows (docs/workflows.md, docs/dev/workflows.md): instructions per
//! role and team settings from a repository folder, installed as plugins
//! are, applied everywhere or to chosen projects, stacked in order.

pub(crate) mod assigned;
pub(crate) mod cli;
pub(crate) mod host;
pub(crate) mod launch;
pub(crate) mod manifest;
pub(crate) mod page;
pub(crate) mod resolve;
pub(crate) mod store;

pub(crate) use crate::base::settings::workflows::{Configured, MAX_ADD, check};
pub(crate) use resolve::configure;

#[cfg(test)]
mod team_choice_tests;
