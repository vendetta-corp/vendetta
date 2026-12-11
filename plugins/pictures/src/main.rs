//! The `pictures` plugin (`draws_pictures`, docs/protocol.md "Pictures"):
//! when it starts and after agents or the history change, it asks the worker
//! which conversations have no picture in its [`style::STYLE`], draws each
//! ([`style::render`]), and reports it. It keeps nothing of its own and runs
//! no timer: an unchanged listing costs one call at most every few seconds.
use anyhow::{Context, Result};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};
use vendetta_protocol::{
    Client, Heartbeat, Topic,
    rpc::ui::{PictureReport, PictureTargets},
};
use vendetta_ui_common::plugin::plugin_table;

mod style;

/// The shortest time between two asks: a running agent's listing changes
/// every few seconds.
const SETTLE: Duration = Duration::from_secs(3);
/// The most pictures one pass draws, so the heartbeat stays fresh; the rest
/// come on the next.
const BATCH: usize = 32;
const CALL_TIME: Duration = Duration::from_secs(30);

/// `[plugins.pictures]`: nothing of its own yet.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    _command: Option<Vec<String>>,
}

fn main() {
    vendetta_protocol::run_main("vendetta-pictures", run);
}

/// Draws and reports up to [`BATCH`] pictures; whether any are left.
fn pass(client: &Client) -> Result<bool> {
    let targets = client
        .request_timeout(
            &PictureTargets {
                style: style::STYLE.to_owned(),
            },
            CALL_TIME,
        )?
        .targets;
    for target in targets.iter().take(BATCH) {
        let slot = style::Slot {
            project: &target.project,
            index: target.index,
        };
        let png = style::render(&target.conversation_key, slot)?;
        let report = PictureReport {
            conversation_key: target.conversation_key.clone(),
            style: style::STYLE.to_owned(),
            png: base64::engine::general_purpose::STANDARD.encode(png),
        };
        // A conversation deleted since it was listed is refused: skip it.
        if let Err(error) = client.request_timeout(&report, CALL_TIME) {
            eprintln!("pictures: {}: {error:#}", target.conversation_key);
        }
    }
    Ok(targets.len() > BATCH)
}

fn run() -> Result<()> {
    let explicit = vendetta_ui_common::plugin::config_flag(
        "vendetta-pictures",
        env!("CARGO_PKG_VERSION"),
        "Draws Vendetta conversations' pictures; started by the notification worker",
    );
    vendetta_protocol::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "pictures")?;
    config.settings.context("Configure [plugins.pictures]")?;
    let client = Client::from_env("pictures")?;
    client.subscribe(&[Topic::Agents, Topic::History, Topic::Resync])?;
    let mut dirty = pass(&client)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("pictures", Duration::from_secs(120));
    let mut asked = Instant::now();
    while heartbeat.running(&client)? {
        if client.next_event(Duration::from_millis(500))?.is_some() {
            client.drain_events()?;
            dirty = true;
        }
        if dirty && asked.elapsed() >= SETTLE {
            asked = Instant::now();
            dirty = pass(&client)?;
        }
    }
    Ok(())
}
