//! The desktop through whichever plugin serves it, the shortcuts plugin on
//! Hyprland and macOS: bringing a window forward, and which window has focus.
//! The core asks no desktop itself.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{sync::atomic::AtomicBool, time::Duration};
use vendetta_protocol::rpc::desktop::{FOCUS_WINDOW, FOCUSED_WINDOW};

/// How long the desktop has to answer.
const DEADLINE: Duration = Duration::from_secs(5);

/// Bring forward the desktop window that holds process `pid`.
pub(crate) fn focus_window(pid: u32) -> Result<()> {
    if crate::people::capabilities::in_worker() {
        ask(FOCUS_WINDOW, json!({ "pid": pid }))?;
        return Ok(());
    }
    let worker = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "desktop")
        .context("Bringing a window forward needs the worker")?;
    worker.call_timeout(
        FOCUS_WINDOW,
        json!({ "pid": pid }),
        DEADLINE + Duration::from_secs(1),
    )?;
    Ok(())
}

/// In the worker: the process of the focused desktop window, 0 with none.
pub(crate) fn focused_window() -> Result<u32> {
    let answer = ask(FOCUSED_WINDOW, json!({}))?;
    Ok(answer["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or(0))
}

/// Calls `method` of the service that serves it, as the worker.
fn ask(method: &str, args: Value) -> Result<Value> {
    let listed = crate::plugins::services::list();
    let service = serving(&listed, method).with_context(|| {
        format!("focus_unavailable: no plugin serves {method}; enable [plugins.shortcuts]")
    })?;
    crate::plugins::services::call_as_worker(
        &service,
        method,
        args,
        None,
        Some(DEADLINE),
        &AtomicBool::new(false),
    )
}

/// The service in a `services` listing that serves `method`.
fn serving(listed: &Value, method: &str) -> Option<String> {
    listed["services"]
        .as_array()?
        .iter()
        .find(|service| {
            service["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|declared| declared["name"] == method)
        })
        .and_then(|service| service["name"].as_str())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_is_whichever_serves_the_method() {
        let listed = json!({"services": [
            {"name": "speech", "methods": [{"name": "offer"}]},
            {"name": "desktop", "methods": [{"name": "focus_window"}, {"name": "focused_window"}]},
        ]});
        assert_eq!(serving(&listed, FOCUS_WINDOW).as_deref(), Some("desktop"));
        assert_eq!(serving(&listed, FOCUSED_WINDOW).as_deref(), Some("desktop"));
        assert_eq!(serving(&json!({"services": []}), FOCUS_WINDOW), None);
    }
}
