//! The resident worker (docs/dev/worker.md): its main loop and what each alert
//! pushes, config reload, file wakes, agents' alerts and timers, and Live
//! Activities.

pub(crate) mod alerts;
pub(crate) mod config_reload;
pub(crate) mod file_wake;
pub(crate) mod live;
pub(crate) mod notifications;
