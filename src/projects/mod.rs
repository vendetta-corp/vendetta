//! Projects: `vendetta.toml`, the file of a project's always-running agents and
//! schedules (`file`), the worker's reconciler for it (`reconcile`), and each
//! project's colour (`colors`); projects as records (`registry`), what
//! repository a folder is in (`identity`), where a project's agent starts
//! (`placing`), and where a declared agent runs (`placement`).

pub(crate) mod branch;
pub(crate) mod colors;
pub(crate) mod file;
pub(crate) mod handle;
pub(crate) use crate::base::project_identity as identity;
pub(crate) mod placement;
pub(crate) mod placing;
pub(crate) mod reconcile;
pub(crate) mod registry;
