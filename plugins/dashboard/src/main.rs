//! The apps' Overview as a plugin page (docs/dev/plugin-ui.md): reads the
//! worker's `overview` and `teams` when agents, project files, tasks, or
//! teams change, at most every 300 ms and at least each minute, and
//! publishes the page and its nav entry. The apps draw and filter it; this
//! plugin holds no state of its own.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_protocol::{Client, Heartbeat, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

mod page;

/// The shortest time between two reads.
const SETTLE: Duration = Duration::from_millis(300);
/// The longest: ages, runs, and tasks move on by the clock.
const RECHECK: Duration = Duration::from_secs(60);
const CALL_TIME: Duration = Duration::from_secs(30);

#[derive(Parser)]
#[command(
    name = "muxscope-dashboard",
    version,
    about = "The Muxscope apps' Overview; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.dashboard]`: nothing of its own yet.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    _command: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    dashboard: Option<Settings>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-dashboard: {error:#}");
        std::process::exit(1);
    }
}

/// Every chat's managers by conversation key, as `teams` lists them.
fn managers(client: &Client) -> Result<HashMap<String, Vec<String>>> {
    let teams = client.call_timeout("teams", json!({}), CALL_TIME)?;
    Ok(serde_json::from_value(teams["managers"].clone()).unwrap_or_default())
}

/// Reads the overview and publishes the page, and the nav entry when its
/// badge changed.
fn publish(client: &Client, badge: &mut Option<usize>) -> Result<()> {
    let overview: Value = client.call_timeout("overview", json!({}), CALL_TIME)?;
    let built = page::build(&overview, &managers(client)?);
    client.call_timeout("ui_set_page", built.page, CALL_TIME)?;
    if *badge != Some(built.needs) {
        client.call_timeout(
            "ui_set_contributions",
            json!({"contributions": page::contributions(built.needs)}),
            CALL_TIME,
        )?;
        *badge = Some(built.needs);
    }
    Ok(())
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    config
        .plugins
        .dashboard
        .context("Configure [plugins.dashboard]")?;
    let client = Client::from_env("dashboard")?;
    client.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::ProjectFiles,
        Topic::Tasks,
        Topic::Teams,
        Topic::Resync,
    ])?;
    let mut badge = None;
    publish(&client, &mut badge)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("dashboard", Duration::from_secs(120));
    let mut read = Instant::now();
    let mut dirty = false;
    while !terminating() {
        heartbeat.beat();
        ensure!(!client.closed(), "Control connection closed");
        if client.next_event(Duration::from_millis(250))?.is_some() {
            client.drain_events()?;
            dirty = true;
        }
        let due = (dirty && read.elapsed() >= SETTLE) || read.elapsed() >= RECHECK;
        if due {
            read = Instant::now();
            dirty = false;
            publish(&client, &mut badge)?;
        }
    }
    Ok(())
}
