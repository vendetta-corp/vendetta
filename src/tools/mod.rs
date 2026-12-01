//! The worker's half of the tools plugin (plugins/tools/AGENTS.md): the
//! targets it serves, each with the skills and MCP tools the resolver gives
//! it (`crate::claude_proxy::current_targets`, the same targets the Claude
//! proxy serves the login to), and its report: each target's state and the
//! sessions using each server, counts only.
pub(crate) mod fleet;
pub(crate) mod migrate;
pub(crate) mod shared;

use anyhow::Result;
use serde_json::{Value, json};

static REPORT: crate::proxies::Report = crate::proxies::Report::new();

/// The tools plugin's targets: every one that takes tools.
pub fn targets_value() -> Result<Value> {
    let targets: Vec<crate::claude_proxy::Target> = crate::claude_proxy::current_targets()?
        .into_iter()
        .filter(|target| target.bridge.is_some())
        .collect();
    Ok(json!({ "targets": targets }))
}

/// A report's shape: targets with their states and counts, nothing more.
fn valid(report: &Value) -> bool {
    report.as_object().is_some_and(|object| object.len() == 1)
        && report["targets"].as_array().is_some_and(|targets| {
            targets.len() <= 4096
                && targets.iter().all(|target| {
                    target.as_object().is_some_and(|fields| {
                        fields.keys().all(|key| {
                            matches!(
                                key.as_str(),
                                "id" | "kind"
                                    | "instance"
                                    | "machine"
                                    | "state"
                                    | "error"
                                    | "mcp_in_use"
                            )
                        })
                    }) && target.get("mcp_in_use").is_none_or(|in_use| {
                        in_use.as_object().is_some_and(|counts| {
                            counts.len() <= 256 && counts.values().all(Value::is_u64)
                        })
                    })
                })
        })
}

/// Every target's in-use counts, to tell when sharing lists should hear of them.
pub fn in_use_all() -> Value {
    json!(
        REPORT
            .get()
            .as_ref()
            .and_then(|report| report["targets"].as_array())
            .into_iter()
            .flatten()
            .map(|target| json!([target["id"], target["mcp_in_use"]]))
            .collect::<Vec<_>>()
    )
}

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(report: Value) -> Result<bool> {
    anyhow::ensure!(valid(&report), "tools_report takes {{targets}}");
    Ok(REPORT.keep(report))
}

/// The plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
}

/// `tools_status`: the latest report, or that the plugin is not running.
pub fn status() -> Value {
    REPORT.status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_kept_only_in_their_shape() {
        let good = json!({"targets": [{"id": "machine:m", "kind": "machine", "instance": null,
            "machine": "m", "state": "ready", "error": null, "mcp_in_use": {"web": 1}}]});
        assert!(valid(&good));
        let mut extra = good.clone();
        extra["targets"][0]["command"] = json!("/bin/x");
        assert!(!valid(&extra));
        assert!(!valid(&json!({"targets": [], "more": 1})));
    }
}
