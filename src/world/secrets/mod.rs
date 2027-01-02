//! The stand-in password manager and worker-secrets integration tests.

mod helpers;
mod tests_agents;
mod tests_config;
mod tests_plugin_keys;
mod tests_roles;
mod vault;

pub(crate) use helpers::Asker;
pub(crate) use vault::{MARKER, PLUGIN, SCHEME, Vault};
