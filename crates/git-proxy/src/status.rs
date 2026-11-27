//! `vendetta claude-proxy status` and `vendetta git-proxy status [--json]`,
//! which both proxy plugins register: the worker's answer to the plugin's
//! status method, as JSON or in the plugin's words.
use anyhow::{Context, Result};
use serde_json::Value;

/// Asks the worker `method` as `client` and prints the answer.
pub fn command(
    client: &str,
    method: &str,
    json_output: bool,
    describe: fn(&Value, u64) -> String,
) -> Result<()> {
    let client = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, client)
        .context("The worker is not running: vendetta notify start")?;
    let status = client.call(method, serde_json::json!({}))?;
    if json_output {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        print!("{}", describe(&status, crate::now_ms()));
    }
    Ok(())
}

/// How long ago `then` was at `now`, both in milliseconds: "5m ago".
pub fn ago(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then) / 1000;
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}
