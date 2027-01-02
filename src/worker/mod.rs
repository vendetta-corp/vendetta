//! The resident worker (docs/dev/worker.md): its main loop and what each alert
//! pushes, config reload, file wakes, agents' alerts and timers, Live
//! Activities, and the activity feed.

pub(crate) mod activity;
pub(crate) mod alerts;
pub(crate) mod cards;
pub(crate) mod config_check;
pub(crate) mod config_edit;
pub(crate) mod config_reload;
pub(crate) mod config_show;
pub(crate) mod coordinator;
pub(crate) mod credentials;
pub(crate) mod fleet;
pub(crate) mod fleet_agents;
pub(crate) mod harnesses;
pub(crate) mod heap;
pub(crate) mod internet;
pub(crate) mod leases;
pub(crate) mod live;
pub(crate) mod moves;
pub(crate) mod notifications;
pub(crate) mod one_call;
pub(crate) mod origin;
pub(crate) mod plugin_keys;
pub(crate) mod plugin_state;
pub(crate) mod proxies;
pub(crate) mod relay;
pub(crate) mod shared_confirmed;
pub(crate) mod shared_settings;
pub(crate) mod status;

#[cfg(test)]
mod team_choice_tests;

#[cfg(test)]
mod link_tests;
