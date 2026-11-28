//! Projects: `vendetta.toml`, the file of a project's always-running agents and
//! schedules (`file`), the worker's reconciler for it (`reconcile`), and each
//! project's colour (`colors`); projects as records (`registry`) and what
//! repository a folder is in (`identity`).

pub(crate) mod branch;
pub(crate) mod colors;
pub(crate) mod file;
pub(crate) mod identity;
pub(crate) mod reconcile;
pub(crate) mod registry;
