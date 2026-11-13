//! The admin's and each instance's app endpoint on the tailnet. The worker
//! names the targets (`tailscale_targets`: an id and a loopback port); this
//! plugin serves each on its port (`tailscale serve --https=PORT`) and, on a
//! tagged node, at its own name (`--service=svc:NAME`, a Tailscale Service),
//! checks whether that name answers, and reports both (`tailscale_report`).
//! A name waits for a tailnet admin's approval until it answers; the worker
//! switches an address to it only then, and the port entry stays.
//!
//! It changes only the entries it serves for a target, recorded in
//! `tailscale/owned.json`; every other serve entry stays as it is.

mod serve;

use anyhow::{Context, Result};
use clap::Parser;
use muxscope_protocol::{Client, Heartbeat, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

/// A pass runs on the worker's events and this often besides.
const PASS: Duration = Duration::from_secs(30);
/// An unchanged report goes again this often, so the worker retries a switch.
const REPEAT: Duration = Duration::from_secs(300);

#[derive(Parser)]
#[command(
    name = "muxscope-tailscale",
    version,
    about = "App endpoints on the tailnet, by port and at their own names; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.tailscale]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// The admin's own name; empty serves the admin by port only. By default
    /// `muxscope-HOST`, HOST this machine's tailnet name, since a Service
    /// name is the whole tailnet's.
    pub(crate) admin: Option<String>,
    /// Each instance's name is this and theirs; empty serves instances by port
    /// only. By default `muxscope-HOST-` (`svc:muxscope-arch-ana`).
    pub(crate) prefix: Option<String>,
    /// What runs `tailscale`: the admin is its operator
    /// (`sudo tailscale set --operator=$USER`, once), so no sudo.
    pub(crate) tailscale: Vec<String>,
    /// What checks a name answers: `curl`.
    pub(crate) curl: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            _enabled: None,
            _command: None,
            admin: None,
            prefix: None,
            tailscale: vec!["tailscale".into()],
            curl: "curl".into(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
    /// A person's worker: the admin's plugin serves them.
    person: Option<toml::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    tailscale: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-tailscale: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let settings = config.plugins.tailscale;
    anyhow::ensure!(
        !settings.tailscale.is_empty(),
        "[plugins.tailscale] tailscale needs a program"
    );
    let client = Client::from_env("tailscale")?;
    let heartbeat = Heartbeat::new("Tailscale", Duration::from_secs(120));
    if config.person.is_some() {
        // The admin's plugin serves every person.
        client.call("report_health", json!({"state": "unavailable"}))?;
        eprintln!("muxscope-tailscale: the admin's plugin serves people; idle");
        while !terminating() && !client.closed() {
            heartbeat.beat();
            thread::sleep(Duration::from_secs(1));
        }
        return Ok(());
    }
    let owned_path = muxscope_protocol::state_directory().join("tailscale/owned.json");
    let mut server = serve::Server::new(&settings, owned_path);
    client.subscribe(&[Topic::Tailscale, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut passed = Instant::now() - PASS;
    let mut reported = (String::new(), Instant::now());
    while !terminating() {
        heartbeat.beat();
        anyhow::ensure!(!client.closed(), "Control connection closed");
        let event = client.next_event(Duration::from_millis(500))?;
        if event.is_none() && passed.elapsed() < PASS {
            continue;
        }
        passed = Instant::now();
        let listed = client.call("tailscale_targets", json!({}))?;
        let targets: Vec<serve::Target> =
            serde_json::from_value(listed["targets"].clone()).context("The worker's targets")?;
        let report: Value = server.pass(&targets, &|| heartbeat.beat());
        let text = report.to_string();
        if text != reported.0 || reported.1.elapsed() >= REPEAT {
            client.call("tailscale_report", report)?;
            reported = (text, Instant::now());
        }
    }
    Ok(())
}
