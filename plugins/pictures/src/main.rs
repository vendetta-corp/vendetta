//! The `pictures` plugin (`draws_pictures`, docs/protocol.md "Pictures"):
//! when it starts and after agents or the history change, it asks the worker
//! which conversations have no picture in its [`style::STYLE`], draws each
//! ([`style::render`]), and reports them together. It keeps nothing of its own
//! and runs no timer: while no new conversation was listed, the worker answers
//! `unchanged` from a number, listing nothing.
use anyhow::{Context, Result};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};
use vendetta_protocol::{
    Client, Heartbeat, Topic,
    rpc::ui::{PictureDrawn, PictureReport, PictureTargets},
};
use vendetta_ui_common::plugin::plugin_table;

mod style;

/// The shortest time between two asks: a running agent's listing changes
/// every few seconds.
const SETTLE: Duration = Duration::from_secs(3);
/// The most pictures one pass draws and reports; the rest come on the next.
const BATCH: usize = 32;
/// A pass's whole time, its two calls and its drawing, well inside the
/// heartbeat's 120 s.
const PASS: Duration = Duration::from_secs(60);
/// One call's longest wait.
const CALL_TIME: Duration = Duration::from_secs(20);

/// Draws a picture for each conversation, which the apps show where you set none.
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
    vendetta_protocol::run_main("vendetta-pictures", run);
}

/// What the plugin knows between passes: the worker's generation of the
/// last answer it drew from, whether that answer had more than a pass drew,
/// and whether an `unchanged` answer since the last event was asked again.
#[derive(Default)]
struct Asked {
    generation: Option<u64>,
    more: bool,
    rechecked: bool,
}

/// Draws and reports up to [`BATCH`] pictures, within [`PASS`]; whether to
/// ask again: some are left, or the answer was `unchanged`, which is asked
/// once more, for every target, in case a conversation was listed just after
/// the event or a report was refused.
fn pass(client: &Client, asked: &mut Asked) -> Result<bool> {
    let started = Instant::now();
    let answer = client.request_timeout(
        &PictureTargets {
            style: style::STYLE.to_owned(),
            since: if asked.more || asked.rechecked {
                None
            } else {
                asked.generation
            },
        },
        CALL_TIME,
    )?;
    if answer.unchanged {
        asked.rechecked = true;
        return Ok(true);
    }
    asked.generation = Some(answer.generation);
    let mut pictures = Vec::new();
    for target in answer.targets.iter().take(BATCH) {
        // Leave the report its call's time.
        if started.elapsed() + CALL_TIME >= PASS {
            break;
        }
        let slot = style::Slot {
            project: &target.project,
            index: target.index,
        };
        let png = style::render(&target.conversation_key, slot)?;
        pictures.push(PictureDrawn {
            conversation_key: target.conversation_key.clone(),
            png: base64::engine::general_purpose::STANDARD.encode(png),
        });
    }
    let drawn = pictures.len();
    if drawn > 0 {
        let kept = client.request_timeout(
            &PictureReport {
                style: style::STYLE.to_owned(),
                pictures,
            },
            CALL_TIME,
        )?;
        // A conversation deleted since it was listed is refused: it is no target next time.
        for refused in kept.pictures.iter().filter(|kept| kept.id.is_none()) {
            eprintln!(
                "pictures: {}: {}",
                refused.conversation_key,
                refused.error.as_deref().unwrap_or("refused")
            );
        }
    }
    asked.more = answer.targets.len() > drawn;
    Ok(asked.more)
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
    let mut asked = Asked::default();
    let mut dirty = pass(&client, &mut asked)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("pictures", Duration::from_secs(120));
    let mut last = Instant::now();
    while heartbeat.running(&client)? {
        if client.next_event(Duration::from_millis(500))?.is_some() {
            client.drain_events()?;
            dirty = true;
            asked.rechecked = false;
        }
        if dirty && last.elapsed() >= SETTLE {
            last = Instant::now();
            dirty = pass(&client, &mut asked)?;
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
            "pictures",
            env!("CARGO_MANIFEST_DIR"),
        );
    }
}
