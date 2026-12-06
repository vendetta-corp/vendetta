//! The worker's side of its plugins (`crates/plugins`): what it does as a
//! harness plugin starts and ends, a harness's `install`, and the tailnet
//! plugin's endpoints (`tailnet`), and plugins installed from a Git
//! repository (`install`).

pub(crate) mod install;
pub(crate) mod page_letters;
pub(crate) mod tailnet;

use crate::config::Config;
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

/// The worker's supervision: a harness plugin's start and end reach the
/// harness registry, a leased plugin runs under its coordinator lease, and
/// a proxy the coordinator runs for this worker waits in standby.
pub(crate) fn supervision() -> vendetta_plugins::Supervision {
    vendetta_plugins::Supervision::new(vendetta_plugins::HarnessHooks {
        spawned: Box::new(crate::agents::harness_plugins::spawned),
        exited: Box::new(crate::agents::harness_plugins::exited),
    })
    .with_leases(std::sync::Arc::new(crate::worker::leases::gate))
    .with_elsewhere(
        crate::worker::proxies::PLUGINS,
        std::sync::Arc::new(crate::worker::proxies::elsewhere),
    )
}

/// Runs harness `id`'s `install`, or with `uninstall` its `uninstall`, in place of this
/// process: its plugin `harness-ID`'s configured command, else Vendetta's own beside this one.
pub(crate) fn install_harness(config: Option<PathBuf>, id: &str, uninstall: bool) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let name = format!("harness-{id}");
    let config = Config::load(config)?;
    let argv = match vendetta_plugins::configured(&config.plugins, &name) {
        Some(plugin) if plugin.manifest(&name).harness => plugin.argv(&name)?,
        Some(_) => bail!("plugins.{name} is not a harness"),
        None => bail!("No harness {id}: a harness plugin is configured as [plugins.{name}]"),
    };
    let (program, arguments) = argv.split_first().context("An empty plugin command")?;
    let error = std::process::Command::new(program)
        .args(arguments)
        .arg(if uninstall { "uninstall" } else { "install" })
        .exec();
    Err(error).with_context(|| format!("Run {program}"))
}

/// Outside the worker: identifies the agents of the enabled harness plugins'
/// kept declarations.
pub(crate) fn identify_kept_harnesses(config: &Config) {
    crate::agents::harness_plugins::identify_kept(
        &vendetta_protocol::state_directory().join("harnesses"),
        &vendetta_plugins::harness_plugins(&config.plugins),
    );
}

/// Keeps the declarations of the enabled harness plugins and forgets the
/// rest. The worker calls it as it starts its plugins and on each reload.
pub(crate) fn configure_harnesses(config: &Config) {
    crate::agents::harness_plugins::configure(
        &vendetta_protocol::state_directory().join("harnesses"),
        &vendetta_plugins::harness_plugins(&config.plugins),
    );
}

/// The harness plugins `config` turns on, installed or not.
pub(crate) fn harness_plugin_names(config: &Config) -> Vec<String> {
    vendetta_plugins::harness_plugin_names(&config.plugins)
}
