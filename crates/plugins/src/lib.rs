//! `[plugins.<name>]` tables and their supervision. The core reads only
//! `command` and `enabled`; every other key belongs to the plugin, which parses
//! its own table.
//!
//! What the worker does with plugins sits beneath: the live processes it
//! trusts (`supervision`), the `vendetta` commands they register
//! (`commands`), services (`services`), and plugin UI (`ui`) and the calls it
//! shares with providers (`calls`). The worker gives it the `[plugins]` tables
//! ([`Plugins`]) and, through [`Supervision::new`], what a harness plugin's
//! start and end change.

pub mod calls;
pub mod commands;
mod config;
mod demand;
mod manifest;
pub mod services;
pub mod started;
mod supervision;
mod supervisor;
pub mod ui;

pub use config::{
    Plugin, Plugins, WithCommands, apps_plugin, configured, enabled_plugins, enabled_plugins_where,
    harness_plugin_names, harness_plugins, harness_plugins_off, installed_harness_ids, pairing,
    sibling, untabled, valid_name, validate, with_commands, with_defaults, with_harnesses,
    without_host_plugins,
};
pub use demand::{
    as_shipped, demand, hold, is_enabled, on_demand, release, ring, secrets_plugin, secrets_plugins,
};
pub use manifest::{
    APP, Keeps, MAX_STATE_FILES, Manifest, Runs, SPEECH, job_owner, kept, plain_name,
    shipped_alert_plugins, shipped_keeping, shipped_manifest, shipped_with_settings, state_folder,
};
pub use supervision::{
    Elsewhere, Grants, HarnessHooks, Supervised, Supervision, supervised_in_file,
};
pub use supervisor::{Changes, SHUTDOWN, Supervisor};

#[cfg(test)]
pub use config::parse_plugins;
#[cfg(test)]
mod tests;
