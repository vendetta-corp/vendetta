//! Projects: `vendetta.toml`, the file of a project's always-running agents and
//! schedules (`file`), the worker's reconciler for it (`reconcile`), and each
//! project's colour (`colors`).

pub(crate) mod colors;
pub(crate) mod file;
pub(crate) mod reconcile;
