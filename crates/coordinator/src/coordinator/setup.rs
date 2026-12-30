//! `vendetta coordinator setup`: a minimal `coordinator.toml`, never over an
//! existing one without `--force`, then the coordinator's service enabled and
//! started.

use crate::service::Service;
use anyhow::{Context, Result, bail, ensure};
use std::net::SocketAddr;

const SERVICE: Service = Service {
    program: "vendetta",
    unit: "vendetta-coordinator.service",
    unit_text: include_str!("../../../../integrations/vendetta-coordinator.service"),
    label: "dev.vendetta.coordinator",
    plist: include_str!("../../../../integrations/dev.vendetta.coordinator.plist"),
};

pub struct Setup {
    pub listen: SocketAddr,
    pub public_url: Option<String>,
    pub master_worker: Option<String>,
    pub force: bool,
}

/// Writes `coordinator.toml` and enables and starts the coordinator's service.
pub fn command(setup: &Setup) -> Result<()> {
    let path = super::config_path();
    if path.exists() && !setup.force {
        bail!(
            "{} exists; rerun with --force to replace it",
            path.display()
        );
    }
    let agents = agents_here(&path)?;
    let text = config_text(setup, agents)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("Make {}", parent.display()))?;
    }
    vendetta_base::files::write_replacing(&path, &text, 0o644)?;
    println!("Wrote {}.", path.display());
    if agents {
        println!(
            "This computer runs a worker, so agents may start on it: `agents = true`. Remove that line to keep them off."
        );
    }
    match SERVICE.start()? {
        Some(started) => println!("{started}"),
        None => {
            println!("No user service manager here; start it with `vendetta coordinator run`.")
        }
    }
    print_next(setup);
    Ok(())
}

/// Whether agents may start on this computer: where a worker runs, or its service is enabled,
/// they do. One this coordinator has already is as the config at `path`, about to be replaced,
/// says.
fn agents_here(path: &std::path::Path) -> Result<bool> {
    if vendetta_protocol_rt::config::same_host_coordinator()
        && let Ok(before) = super::Config::load_tolerant(path)
    {
        return Ok(before.coordinator.agents);
    }
    Ok(vendetta_protocol_rt::worker("coordinator-setup").is_ok()
        || crate::service::worker_enabled()? == Some(true))
}

fn print_next(setup: &Setup) {
    let url = setup.public_url.as_deref().map_or_else(
        || format!("https://THIS-HOST:{}", setup.listen.port()),
        |url| url.trim_end_matches('/').to_owned(),
    );
    println!(
        "\nNext:\n\
         \x20 Reach it from your other hosts over TLS: in coordinator.toml, set\n\
         \x20 [plugins.tailscale] coordinator = \"vendetta-coordinator\", or use your own proxy.\n\
         \x20 vendetta coordinator invite             here, once for each worker\n\
         \x20 vendetta coordinator join {url} CODE    on that worker\n\
         \x20 vendetta coordinator workers            here, to see them linked"
    );
}

/// `[coordinator]` with `listen`, `public_url` and `master_worker` when given, and `agents`
/// when they may start here, checked as `coordinator run` reads it.
fn config_text(setup: &Setup, agents: bool) -> Result<String> {
    let mut table = toml::Table::new();
    table.insert("listen".into(), setup.listen.to_string().into());
    if let Some(url) = &setup.public_url {
        table.insert("public_url".into(), url.trim_end_matches('/').into());
    }
    if let Some(name) = &setup.master_worker {
        ensure!(!name.trim().is_empty(), "--master-worker names a worker");
        table.insert("master_worker".into(), name.as_str().into());
    }
    if agents {
        table.insert("agents".into(), true.into());
    }
    let body = toml::to_string(&toml::Table::from_iter([(
        "coordinator".to_owned(),
        toml::Value::Table(table),
    )]))?;
    let text = format!(
        "# The coordinator (docs/coordinator.md), written by `vendetta coordinator setup`.\n{body}"
    );
    super::Config::parse(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(public_url: Option<&str>, master_worker: Option<&str>) -> Setup {
        Setup {
            listen: SocketAddr::from(([127, 0, 0, 1], 8760)),
            public_url: public_url.map(str::to_owned),
            master_worker: master_worker.map(str::to_owned),
            force: false,
        }
    }

    #[test]
    fn the_config_has_only_what_was_given() {
        let text = config_text(&setup(None, None), false).unwrap();
        let config = super::super::Config::parse(&text).unwrap();
        assert_eq!(config.coordinator, super::super::Settings::default());
        let text = config_text(
            &setup(Some("https://fleet.example.ts.net/"), Some("desk")),
            true,
        )
        .unwrap();
        let config = super::super::Config::parse(&text).unwrap();
        assert_eq!(
            config.coordinator.public_url.as_deref(),
            Some("https://fleet.example.ts.net")
        );
        assert_eq!(config.coordinator.master_worker.as_deref(), Some("desk"));
        assert!(config.coordinator.agents);
        assert!(config_text(&setup(Some("ftp://x"), None), false).is_err());
        let mut open = setup(None, None);
        open.listen = SocketAddr::from(([0, 0, 0, 0], 8760));
        assert!(config_text(&open, false).is_err());
    }

    #[test]
    fn a_stop_leaves_the_plugins_their_time_to_end() {
        let seconds = |text: &str, before: &str| -> u64 {
            let (_, rest) = text.split_once(before).unwrap();
            let end = rest.find(|it: char| !it.is_ascii_digit()).unwrap();
            rest[..end].parse().unwrap()
        };
        let plugins = vendetta_plugins::SHUTDOWN.as_secs();
        assert!(seconds(SERVICE.unit_text, "TimeoutStopSec=") > plugins);
        let exit = "<key>ExitTimeOut</key><integer>";
        assert!(seconds(SERVICE.plist, exit) > plugins);
    }
}
