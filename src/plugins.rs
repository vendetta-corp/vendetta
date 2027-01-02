//! The worker's side of its plugins (`crates/plugins`): what it does as a
//! harness plugin starts and ends, a harness's `install`, and the tailnet
//! plugin's endpoints (`tailnet`), and plugins installed from a Git
//! repository (`install`), and every plugin turned on or off (`switch`).

pub(crate) mod install;
pub(crate) mod page_letters;
pub(crate) mod switch;

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use vendetta_base::config::Config;

/// The worker's supervision: a harness plugin's start and end reach the
/// harness registry, a plugin that runs once runs under its coordinator's grant, and
/// a proxy the coordinator runs for this worker waits in standby.
pub(crate) fn supervision() -> vendetta_plugins::Supervision {
    vendetta_plugins::Supervision::new(vendetta_plugins::HarnessHooks {
        spawned: Box::new(vendetta_agents::agents::harness_plugins::spawned),
        exited: Box::new(vendetta_agents::agents::harness_plugins::exited),
    })
    .with_grants(std::sync::Arc::new(crate::worker::leases::Grants))
    .with_elsewhere(
        vendetta_base::proxies::PLUGINS,
        std::sync::Arc::new(crate::worker::proxies::elsewhere),
    )
    .with_state_file(
        vendetta_protocol_rt::state_directory()
            .join("plugins")
            .join("supervised.json"),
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
        None if vendetta_plugins::shipped_manifest(&name).is_some() => {
            bail!("The {name} plugin is off; turn it on with `vendetta plugin enable {name}`")
        }
        None => {
            let ids: Vec<String> = vendetta_plugins::harness_plugin_names(&config.plugins)
                .iter()
                .filter_map(|name| name.strip_prefix("harness-").map(str::to_owned))
                .collect();
            bail!(
                "No coding agent {id} here; name one of {}, or add its plugin with `vendetta plugin install`",
                ids.join(", ")
            )
        }
    };
    let (program, arguments) = argv.split_first().context("An empty plugin command")?;
    let error = vendetta_instance::command(program)
        .args(arguments)
        .arg(if uninstall { "uninstall" } else { "install" })
        .exec();
    Err(error).with_context(|| format!("Run {program}"))
}

/// Tells the grants what the config says of this computer: what it lacks for each plugin
/// that runs once, and which of the others the rules keep off it. `raw` is the
/// effective config.
pub(crate) fn judge(config: &Config, raw: &toml::Table) {
    use vendetta_protocol::rpc::coordinator::Lacks;
    let mut found = std::collections::BTreeMap::new();
    let mut barred = std::collections::BTreeSet::new();
    let mut absent = std::collections::BTreeMap::new();
    let place = vendetta_projects::rules::place("");
    let mut plugins = config.plugins.clone();
    vendetta_plugins::with_defaults(&mut plugins);
    for (name, plugin) in plugins.iter().filter(|(_, plugin)| plugin.enabled) {
        if plugin.manifest(name).runs != vendetta_plugins::Runs::Once
            && let Some(place) = &place
            && vendetta_base::placement::plugin_on(&config.placement, name, false, place).is_err()
        {
            barred.insert(name.clone());
        }
        let Some(job) = plugin.job(name) else {
            continue;
        };
        if let Ok(argv) = plugin.argv(name)
            && let Some(program) = argv.first().filter(|program| !installed(program))
        {
            absent.insert(job.clone(), program.clone());
        }
        if name == vendetta_base::proxies::GIT_PLUGIN
            && crate::worker::proxies::holder::git_hosts().is_empty()
        {
            found.insert(job, Lacks::NotSetUp("it needs hosts".into()));
        } else if let Some((parts, _)) = crate::worker::config_check::lacks(name, raw).first() {
            let key = parts.join(".");
            found.insert(job, Lacks::NotSetUp(format!("it needs {key}")));
        }
    }
    crate::worker::plugin_state::declared(
        (config.plugins.iter())
            .filter(|(name, _)| vendetta_plugins::shipped_manifest(name).is_none())
            .map(|(name, plugin)| {
                let takes = plugin.job(name).filter(|_| !plugin.state().is_empty());
                (
                    name.clone(),
                    takes.map(|job| (job, plugin.state().to_vec())),
                )
            })
            .collect(),
    );
    crate::worker::leases::judged(found, absent, barred);
}

/// Whether `program`, a path or a name on `PATH`, is here.
pub(crate) fn installed(program: &str) -> bool {
    if program.contains('/') {
        std::path::Path::new(program).exists()
    } else {
        vendetta_protocol_rt::programs::on_path(program).is_ok()
    }
}

/// Keeps the declarations of the enabled harness plugins and forgets the
/// rest. The worker calls it as it starts its plugins and on each reload.
pub(crate) fn configure_harnesses(config: &Config) {
    let plugins = vendetta_plugins::harness_plugins(&config.plugins);
    let on_demand: Vec<String> = plugins
        .iter()
        .filter(|name| {
            vendetta_plugins::configured(&config.plugins, name)
                .is_some_and(|plugin| plugin.manifest(name).on_demand)
        })
        .cloned()
        .collect();
    vendetta_agents::agents::harness_plugins::configure(
        &vendetta_protocol_rt::state_directory().join("harnesses"),
        &plugins,
        &on_demand,
    );
}
