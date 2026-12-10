//! Projects: `vendetta.toml`, the file of a project's always-running agents and
//! schedules (`file`), the worker's reconciler for it (`reconcile`), and each
//! project's colour (`colors`); projects as records (`registry`), what
//! repository a folder is in (`identity`), where a project's agent starts
//! (`placing`), and where a declared agent runs (`placement`).

pub mod branch;
pub mod colors;
pub mod file;
pub mod handle;
pub use crate::base::project_identity as identity;
pub mod placement;
pub mod placing;
pub mod reconcile;
pub mod registry;
