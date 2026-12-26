//! `vendetta coordinator setup`: a minimal `coordinator.toml`, never over an
//! existing one without `--force`, then the coordinator's service enabled and
//! started: the systemd user unit, or the launchd agent, each placed from
//! `integrations/` when install.sh has not placed it.

use anyhow::{Context, Result, bail, ensure};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
};

const UNIT: &str = "vendetta-coordinator.service";
const UNIT_TEXT: &str = include_str!("../../../../integrations/vendetta-coordinator.service");
const LABEL: &str = "dev.vendetta.coordinator";
const PLIST_TEXT: &str = include_str!("../../../../integrations/dev.vendetta.coordinator.plist");

pub struct Setup {
    pub listen: SocketAddr,
    pub public_url: Option<String>,
    pub master_worker: Option<String>,
    pub force: bool,
}

pub fn command(setup: Setup) -> Result<()> {
    let path = super::config_path();
    if path.exists() && !setup.force {
        bail!(
            "{} exists; rerun with --force to replace it",
            path.display()
        );
    }
    let text = config_text(&setup)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("Make {}", parent.display()))?;
    }
    vendetta_base::files::write_replacing(&path, &text, 0o644)?;
    println!("Wrote {}.", path.display());
    match start()? {
        Some(started) => println!("{started}"),
        None => println!("No user service manager here; start it with `vendetta coordinator run`."),
    }
    let url = setup.public_url.as_deref().map_or_else(
        || format!("https://THIS-HOST:{}", setup.listen.port()),
        |url| url.trim_end_matches('/').to_owned(),
    );
    println!(
        "\nNext:\n\
         \x20 Reach it from your other hosts over TLS: on this host's worker, set\n\
         \x20 [plugins.tailscale] coordinator = \"vendetta-coordinator\", or use your own proxy.\n\
         \x20 vendetta coordinator invite             here, once for each worker\n\
         \x20 vendetta coordinator join {url} CODE    on that worker\n\
         \x20 vendetta coordinator workers            here, to see them linked"
    );
    Ok(())
}

/// `[coordinator]` with `listen`, and `public_url` and `master_worker` when
/// given, checked as `coordinator run` reads it.
fn config_text(setup: &Setup) -> Result<String> {
    let mut table = toml::Table::new();
    table.insert("listen".into(), setup.listen.to_string().into());
    if let Some(url) = &setup.public_url {
        table.insert("public_url".into(), url.trim_end_matches('/').into());
    }
    if let Some(name) = &setup.master_worker {
        ensure!(!name.trim().is_empty(), "--master-worker names a worker");
        table.insert("master_worker".into(), name.as_str().into());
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

/// Enables and (re)starts the service; `None` without a user service manager.
fn start() -> Result<Option<String>> {
    if cfg!(target_os = "macos") {
        return launchd().map(Some);
    }
    let user_manager = vendetta_instance::command("systemctl")
        .args(["--user", "show-environment"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !user_manager {
        return Ok(None);
    }
    let unit = config_home()?.join("systemd/user").join(UNIT);
    place(&unit, UNIT_TEXT)?;
    for args in [
        &["daemon-reload"][..],
        &["enable", UNIT],
        &["restart", UNIT],
    ] {
        run("systemctl", &[&["--user"][..], args].concat())?;
    }
    Ok(Some(format!(
        "Started {UNIT}; it runs from login on. Stop it with `systemctl --user disable --now {UNIT}`."
    )))
}

fn launchd() -> Result<String> {
    let home =
        PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").context("HOME is not set")?);
    let plist = home
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    let binary = crate::update::layout::Layout::new()?.bin.join("vendetta");
    let path = vendetta_instance::var("PATH").unwrap_or_default();
    place(&plist, &render_plist(&binary.to_string_lossy(), &path))?;
    // SAFETY: getuid has no preconditions.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let service = format!("{domain}/{LABEL}");
    // The agent is placed disabled; enabling it lasts across logins.
    run("launchctl", &["enable", &service])?;
    let _ = vendetta_instance::command("launchctl")
        .args(["bootout", &service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    run(
        "launchctl",
        &["bootstrap", &domain, &plist.to_string_lossy()],
    )?;
    Ok(format!(
        "Started {LABEL}; it runs from login on. Stop it with `launchctl bootout {service}` and `launchctl disable {service}`."
    ))
}

/// The launchd agent from its template, as install.sh renders it.
fn render_plist(binary: &str, path: &str) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    PLIST_TEXT
        .replace("@VENDETTA@", &xml(binary))
        .replace("@PATH@", &xml(path))
}

/// Writes a service file that is not there yet; install.sh's stays.
fn place(path: &Path, text: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("Make {}", parent.display()))?;
    }
    vendetta_base::files::write_replacing(path, text, 0o644)
}

fn config_home() -> Result<PathBuf> {
    vendetta_base::config::default_path()
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .context("No config folder")
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = vendetta_instance::command(program)
        .args(args)
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("Run {program}"))?;
    ensure!(
        status.success(),
        "`{program} {}` failed ({status})",
        args.join(" ")
    );
    Ok(())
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
        let text = config_text(&setup(None, None)).unwrap();
        let config = super::super::Config::parse(&text).unwrap();
        assert_eq!(config.coordinator, super::super::Settings::default());
        let text =
            config_text(&setup(Some("https://fleet.example.ts.net/"), Some("desk"))).unwrap();
        let config = super::super::Config::parse(&text).unwrap();
        assert_eq!(
            config.coordinator.public_url.as_deref(),
            Some("https://fleet.example.ts.net")
        );
        assert_eq!(config.coordinator.master_worker.as_deref(), Some("desk"));
        assert!(config_text(&setup(Some("ftp://x"), None)).is_err());
        let mut open = setup(None, None);
        open.listen = SocketAddr::from(([0, 0, 0, 0], 8760));
        assert!(config_text(&open).is_err());
    }

    #[test]
    fn a_stop_leaves_the_plugins_their_time_to_end() {
        let seconds = |text: &str, before: &str| -> u64 {
            let (_, rest) = text.split_once(before).unwrap();
            let end = rest.find(|it: char| !it.is_ascii_digit()).unwrap();
            rest[..end].parse().unwrap()
        };
        let plugins = vendetta_plugins::SHUTDOWN.as_secs();
        assert!(seconds(UNIT_TEXT, "TimeoutStopSec=") > plugins);
        let exit = "<key>ExitTimeOut</key><integer>";
        assert!(seconds(PLIST_TEXT, exit) > plugins);
    }

    #[test]
    fn the_plist_names_the_binary_escaped() {
        let plist = render_plist("/Users/a&b/.local/bin/vendetta", "/usr/bin:/bin");
        assert!(plist.contains("<string>/Users/a&amp;b/.local/bin/vendetta</string>"));
        assert!(plist.contains("<string>/usr/bin:/bin</string>"));
        assert!(plist.contains(LABEL) && !plist.contains('@'));
    }
}
