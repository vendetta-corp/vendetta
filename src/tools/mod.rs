//! The worker's half of the tools plugin (plugins/tools/AGENTS.md): the
//! targets it serves, each with the skills and MCP tools the resolver gives
//! it (`vendetta_people::claude_proxy::current_targets`, the same targets the Claude
//! proxy serves the login to), and its report: each target's state and the
//! sessions using each server, counts only.
pub(crate) mod fleet;
pub(crate) mod page;
use vendetta_people::people::sharing::reported as shared;

use anyhow::Result;
use serde_json::{Value, json};
use vendetta_protocol::rpc::ui::{
    PluginState, ProxyTarget, ToolsReport, ToolsState, ToolsTargetList, ToolsTargetState,
};

vendetta_instance::instance_local! {
    static REPORT: vendetta_people::proxies::Report = vendetta_people::proxies::Report::new();
}

/// The tools plugin's targets: every one that takes tools; and while a
/// picker is open in the apps, the other gateways it shows, everything
/// listed (`browse`).
pub fn targets_value() -> Result<ToolsTargetList> {
    let targets = vendetta_people::claude_proxy::current_targets()?
        .iter()
        .filter(|target| target.bridge.is_some())
        .map(vendetta_people::claude_proxy::Target::wire)
        .collect();
    let browse = page::browsing();
    let providers = if browse {
        fleet::providers()
    } else {
        Vec::new()
    };
    Ok(ToolsTargetList {
        targets,
        browse,
        providers,
    })
}

/// A report's shape: targets with their states and counts, nothing more.
fn valid(report: &Value) -> bool {
    report.as_object().is_some_and(|object| {
        object
            .keys()
            .all(|key| matches!(key.as_str(), "targets" | "offered"))
    }) && (report["offered"].is_null() || report["offered"].is_boolean())
        && report["targets"].as_array().is_some_and(|targets| {
            targets.len() <= 4096
                && targets.iter().all(|target| {
                    target.as_object().is_some_and(|fields| {
                        fields.keys().all(|key| {
                            matches!(
                                key.as_str(),
                                "id" | "kind"
                                    | "instance"
                                    | "sandbox"
                                    | "state"
                                    | "error"
                                    | "mcp_in_use"
                                    | "served"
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
pub fn report(report: &ToolsReport) -> Result<bool> {
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "tools_report takes {{targets}}");
    Ok(REPORT.keep(report))
}

/// The plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
}

/// Whether this worker's gateway is offered to the fleet now: its plugin
/// runs and its config does not keep it.
pub fn offered() -> bool {
    REPORT
        .get()
        .is_some_and(|report| report["offered"] != false)
}

/// `tools_status`: the latest report, or that the plugin is not running.
pub fn status() -> ToolsState {
    match REPORT
        .get()
        .and_then(|report| serde_json::from_value::<ToolsReport>(report).ok())
    {
        Some(report) => {
            let wanted = targets_value().map(|list| list.targets).unwrap_or_default();
            ToolsState {
                pending: pending(&wanted, &report.targets),
                targets: report.targets,
                offered: report.offered,
                plugin: PluginState::Running,
            }
        }
        None => ToolsState::default(),
    }
}

/// The targets whose picks the plugin's report does not show served yet,
/// but for those it reports in error: a target it has not heard of is
/// pending too.
fn pending(wanted: &[ProxyTarget], reported: &[ToolsTargetState]) -> Vec<String> {
    wanted
        .iter()
        .filter(|target| {
            reported
                .iter()
                .find(|state| state.id == target.id)
                .is_none_or(|state| {
                    state.state != "error" && state.served.as_ref() != Some(&target.shared)
                })
        })
        .map(|target| target.id.clone())
        .collect()
}

/// `vendetta tools status [--json]`: as the worker last heard it.
pub fn status_command(json_output: bool) -> Result<()> {
    let client =
        vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "tools-status")?;
    let status = client.call("tools_status", json!({}))?;
    let sources = client.call("sharing_sources", json!({"kind": "mcp", "to": "everyone"}))?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"status": status, "servers": sources["items"]}))?
        );
        return Ok(());
    }
    print!("{}", describe(&status, &sources));
    Ok(())
}

fn describe(status: &Value, sources: &Value) -> String {
    let mut out = String::new();
    if status["plugin"] != "running" {
        out.push_str(
            "The tools plugin is not running: add [plugins.tools] and restart the worker.\n",
        );
        return out;
    }
    let offered = status["offered"] != false;
    out.push_str(&format!(
        "Tools plugin: running, {}\n",
        if offered {
            "offered to the fleet"
        } else {
            "not offered to the fleet"
        }
    ));
    out.push_str("Servers:\n");
    let items = sources["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        out.push_str("  none\n");
    }
    for item in items {
        let mut line = format!(
            "  {:<24} {}",
            item["title"].as_str().unwrap_or_default(),
            item["state"].as_str().unwrap_or_default()
        );
        if let Some(reason) = item["reason"].as_str() {
            line.push_str(&format!(" ({reason})"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("Targets:\n");
    for target in status["targets"].as_array().into_iter().flatten() {
        let in_use: Vec<String> = target["mcp_in_use"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, count)| count.as_u64().unwrap_or(0) > 0)
            .map(|(server, count)| format!("{server} {count}"))
            .collect();
        let mut line = format!(
            "  {:<40} {}",
            target["id"].as_str().unwrap_or_default(),
            target["state"].as_str().unwrap_or_default()
        );
        if !in_use.is_empty() {
            line.push_str(&format!(", in use: {}", in_use.join(", ")));
        }
        if let Some(error) = target["error"].as_str() {
            line.push_str(&format!(" ({error})"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_says_the_plugin_servers_and_targets() {
        let status = json!({"plugin": "running", "offered": true, "targets": [
            {"id": "sandbox:shop", "state": "ready", "error": null, "mcp_in_use": {"web": 2, "stand": 0}}]});
        let sources = json!({"items": [{"title": "web", "state": "ok"},
                                       {"title": "broken", "state": "failed", "reason": "Couldn't start"}]});
        let text = describe(&status, &sources);
        assert!(text.contains("offered to the fleet"), "{text}");
        assert!(
            text.contains("broken") && text.contains("(Couldn't start)"),
            "{text}"
        );
        assert!(
            text.contains("sandbox:shop")
                && text.contains("in use: web 2")
                && !text.contains("stand 0"),
            "{text}"
        );
        assert!(describe(&json!({"plugin": "unavailable"}), &json!({})).contains("not running"));
    }

    #[test]
    fn reports_are_kept_only_in_their_shape() {
        let good = json!({"targets": [{"id": "sandbox:m", "kind": "sandbox", "instance": null,
            "sandbox": "m", "state": "ready", "error": null, "mcp_in_use": {"web": 1}}]});
        assert!(valid(&good));
        let mut extra = good.clone();
        extra["targets"][0]["command"] = json!("/bin/x");
        assert!(!valid(&extra));
        assert!(!valid(&json!({"targets": [], "more": 1})));
    }

    #[test]
    fn a_target_is_pending_until_its_report_serves_its_picks() {
        let names = |mcp: &[&str]| vendetta_protocol::rpc::ui::SharedNames {
            mcp: mcp.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        };
        let target = |id: &str, mcp: &[&str]| ProxyTarget {
            id: id.into(),
            shared: names(mcp),
            ..Default::default()
        };
        let state = |id: &str, served: Option<&[&str]>, state: &str| ToolsTargetState {
            id: id.into(),
            state: state.into(),
            served: served.map(names),
            ..Default::default()
        };
        let wanted = [
            target("host", &["stand@coordinator"]),
            target("sandbox:a", &[]),
            target("sandbox:b", &["web"]),
            target("sandbox:c", &["web"]),
        ];
        let reported = [
            state("host", Some(&[]), "ready"),
            state("sandbox:a", Some(&[]), "ready"),
            state("sandbox:b", None, "error"),
        ];
        assert_eq!(pending(&wanted, &reported), ["host", "sandbox:c"]);
        let served = [state("host", Some(&["stand@coordinator"]), "ready")];
        assert_eq!(pending(&wanted[..1], &served), Vec::<String>::new());
    }
}
