//! The admin's and each instance's app endpoint, and this computer's
//! coordinator, on the tailnet. The worker
//! names the targets (`expose_targets`: an id and a loopback port); this
//! plugin serves each on its port (`tailscale serve --https=PORT`) and, on a
//! tagged node, at its own name (`--service=svc:NAME`, a Tailscale Service),
//! checks whether that name answers, and reports both (`expose_report`),
//! with what the owner does to approve a waiting name (`wording.rs`).
//! A name waits for a tailnet admin's approval until it answers; the worker
//! switches an address to it only then, and the port entry stays.
//!
//! A plugin's public path (`public:PLUGIN:NAME`) is served on the internet
//! with Funnel on port 8443, only while nothing else uses that port.
//!
//! It changes only the entries it serves for a target, recorded in
//! `tailscale/owned.json`; every other serve entry stays as it is.

mod serve;
mod wording;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use vendetta_protocol::{Client, Heartbeat, Topic};
use vendetta_ui_common::plugin::plugin_table;

/// A pass runs on the worker's events and this often besides.
const PASS: Duration = Duration::from_secs(30);
/// An unchanged report goes again this often, so the worker retries a switch.
const REPEAT: Duration = Duration::from_secs(300);

/// `[plugins.tailscale]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// The admin's own name; empty serves the admin by port only. By default
    /// `vendetta-HOST`, HOST this machine's tailnet name, since a Service
    /// name is the whole tailnet's.
    pub(crate) admin: Option<String>,
    /// Each instance's name is this and theirs; empty serves instances by port
    /// only. By default `vendetta-HOST-` (`svc:vendetta-arch-ana`).
    pub(crate) prefix: Option<String>,
    /// The Service name of this computer's coordinator; the worker names it a
    /// target (`coordinator`) only while this is set. "" serves it by port only.
    pub(crate) coordinator: Option<String>,
    /// What runs `tailscale`: the admin is its operator
    /// (`sudo tailscale set --operator=$USER`, once), so no sudo.
    pub(crate) tailscale: Vec<String>,
    /// What checks a name answers: `curl`.
    pub(crate) curl: String,
    /// The plugins whose paths (`expose_public`) are served on the internet,
    /// with Funnel on port 8443. The worker reads it.
    #[serde(rename = "public")]
    _public: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            _enabled: None,
            _command: None,
            admin: None,
            prefix: None,
            coordinator: None,
            tailscale: vec!["tailscale".into()],
            curl: "curl".into(),
            _public: Vec::new(),
        }
    }
}

fn main() {
    vendetta_protocol::run_main("vendetta-tailscale", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_ui_common::plugin::config_flag(
        "vendetta-tailscale",
        env!("CARGO_PKG_VERSION"),
        "App endpoints on the tailnet, by port and at their own names; started by the notification worker",
    );
    vendetta_protocol::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "tailscale")?;
    let settings = config.settings.unwrap_or_default();
    anyhow::ensure!(
        !settings.tailscale.is_empty(),
        "[plugins.tailscale] tailscale needs a program"
    );
    let client = Client::from_env("tailscale")?;
    let heartbeat = Heartbeat::new("Tailscale", Duration::from_secs(120));
    if config.person {
        // The admin's plugin serves every person.
        return vendetta_protocol::idle(
            &client,
            &heartbeat,
            "vendetta-tailscale: the admin's plugin serves people; idle",
        );
    }
    let owned_path = vendetta_protocol::state_directory().join("tailscale/owned.json");
    let mut server = serve::Server::new(&settings, owned_path);
    client.subscribe(&[Topic::Expose, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut passed = Instant::now() - PASS;
    let mut reported = (String::new(), Instant::now());
    while heartbeat.running(&client)? {
        let event = client.next_event(Duration::from_millis(500))?;
        if event.is_none() && passed.elapsed() < PASS {
            continue;
        }
        passed = Instant::now();
        let listed = client.call("expose_targets", json!({}))?;
        let targets: Vec<serve::Target> =
            serde_json::from_value(listed["targets"].clone()).context("The worker's targets")?;
        let mut report: Value = server.pass(&targets, &|| heartbeat.beat());
        wording::annotate(&mut report);
        let text = report.to_string();
        if text != reported.0 || reported.1.elapsed() >= REPEAT {
            client.call("expose_report", report)?;
            reported = (text, Instant::now());
        }
    }
    Ok(())
}
