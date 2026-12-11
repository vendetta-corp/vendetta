//! The apps' Overview as a plugin page (docs/dev/plugin-ui.md): reads the
//! worker's `overview` and `teams` when agents, project files, tasks, or
//! teams change, at most every 300 ms and at least each minute, and
//! publishes the page and its nav entry. The apps draw and filter it; this
//! plugin holds no state of its own.
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Heartbeat, Topic};
use vendetta_ui_common::plugin::plugin_table;

mod page;
mod resources;

/// The shortest time between two reads.
const SETTLE: Duration = Duration::from_millis(300);
/// The longest: ages, runs, and tasks move on by the clock.
const RECHECK: Duration = Duration::from_secs(60);
const CALL_TIME: Duration = Duration::from_secs(30);
/// How often the Resources card's figures are read, while that plugin runs. An
/// owned test worker shortens it with `VENDETTA_TEST_DASHBOARD_RESOURCES_MS`.
fn resources_every() -> Duration {
    std::env::var("VENDETTA_TEST_DASHBOARD_RESOURCES_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(Duration::from_secs(10), Duration::from_millis)
}

/// The apps' Overview: your agents in lanes by what they need, with filters and notices.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
}

fn main() {
    vendetta_protocol::run_main("vendetta-dashboard", run);
}

/// Every chat's managers by conversation key, as `teams` lists them.
fn managers(client: &Client) -> Result<HashMap<String, Vec<String>>> {
    let teams = client.call_timeout("teams", json!({}), CALL_TIME)?;
    Ok(serde_json::from_value(teams["managers"].clone()).unwrap_or_default())
}

/// The Resources plugin's `summary`, or nothing while it does not run.
fn resources_summary(client: &Client) -> Value {
    client
        .call_timeout(
            "service_call",
            json!({"service": "resources", "method": "summary", "deadline_ms": 5000}),
            Duration::from_secs(6),
        )
        .map(resources::shown)
        .unwrap_or(Value::Null)
}

/// Reads the overview and publishes the page, and the nav entry when its
/// badge changed.
fn publish(client: &Client, badge: &mut Option<usize>, resources: &Value) -> Result<()> {
    let overview: Value = client.call_timeout("overview", json!({}), CALL_TIME)?;
    let mut built = page::build(&overview, &managers(client)?);
    resources::add(&mut built.page, resources);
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
    let explicit = vendetta_ui_common::plugin::config_flag(
        "vendetta-dashboard",
        env!("CARGO_PKG_VERSION"),
        "The Vendetta apps' Overview; started by the notification worker",
    );
    vendetta_protocol::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "dashboard")?;
    config.settings.context("Configure [plugins.dashboard]")?;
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
    let mut summary = resources_summary(&client);
    let mut summary_read = Instant::now();
    publish(&client, &mut badge, &summary)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("dashboard", Duration::from_secs(120));
    let mut read = Instant::now();
    let mut dirty = false;
    let every = resources_every();
    while heartbeat.running(&client)? {
        if client.next_event(Duration::from_millis(250))?.is_some() {
            client.drain_events()?;
            dirty = true;
        }
        if summary_read.elapsed() >= every {
            summary_read = Instant::now();
            let fresh = resources_summary(&client);
            dirty |= fresh != summary;
            summary = fresh;
        }
        let due = (dirty && read.elapsed() >= SETTLE) || read.elapsed() >= RECHECK;
        if due {
            read = Instant::now();
            dirty = false;
            publish(&client, &mut badge, &summary)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "dashboard",
            env!("CARGO_MANIFEST_DIR"),
        );
    }
}
