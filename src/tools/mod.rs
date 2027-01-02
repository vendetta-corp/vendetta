//! The worker's half of the tools plugin (plugins/tools/AGENTS.md): the
//! targets it serves, each with the skills and MCP tools the resolver gives
//! it (`vendetta_people::claude_proxy::current_targets`, the same targets the Claude
//! proxy serves the login to), and its report: each target's state and the
//! sessions using each server, counts only.
pub(crate) mod pipe;

use anyhow::Result;
use serde_json::{Value, json};
use vendetta_protocol::rpc::ui::{
    PluginState, ProxyTarget, ToolsRegistration, ToolsReport, ToolsState, ToolsTargetList,
    ToolsTargetState,
};

vendetta_instance::instance_local! {
    static REPORT: vendetta_people::proxies::Report = vendetta_people::proxies::Report::new();
}

/// The tools plugin's targets: every one that takes tools.
pub fn targets_value() -> Result<ToolsTargetList> {
    let targets = vendetta_people::claude_proxy::current_targets()?
        .iter()
        .filter(|target| target.bridge.is_some())
        .map(vendetta_people::claude_proxy::Target::wire)
        .collect();
    Ok(ToolsTargetList { targets })
}

/// A report's shape: targets with their states and counts, nothing more.
fn valid(report: &Value) -> bool {
    report.as_object().is_some_and(|object| {
        object
            .keys()
            .all(|key| matches!(key.as_str(), "targets" | "library"))
    }) && (report["library"].is_null() || report["library"].is_object())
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
                                    | "dir"
                                    | "inside"
                                    | "revision"
                                    | "skills"
                                    | "gateway"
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
    let parsed = report;
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "tools_report takes {{targets}}");
    vendetta_people::people::sandboxes::link::heard_tools(&parsed.targets);
    Ok(REPORT.keep(report))
}

/// The folders this worker's own harnesses register, from the last report:
/// the host's (`kind` `host`, `dir` as its processes see it), or in a
/// sandbox's own worker the one target the host reports into it
/// (`sandbox` or `person`, `dir` as seen inside). A target left out is
/// removed; one whose folder is not there yet is registered as far as its
/// harness can. A moved revision reloads the harnesses' sessions. Other
/// targets' folders are in sandboxes and containers, where their own
/// worker's harnesses register them.
pub fn register_reported() {
    let report = REPORT
        .get()
        .and_then(|report| serde_json::from_value::<ToolsReport>(report).ok());
    let inside = vendetta_base::settings::sandboxes::inside();
    let mine = report
        .iter()
        .flat_map(|report| &report.targets)
        .filter(|target| {
            if inside {
                matches!(target.kind.as_str(), "sandbox" | "person")
            } else {
                target.kind == "host"
            }
        })
        .filter_map(|target| {
            Some((
                target.id.clone(),
                target.dir.clone()?.into(),
                vendetta_agents::agents::harness_tools::Content {
                    revision: target.revision,
                    skills: target.skills.clone().unwrap_or_default(),
                    gateway: target.gateway.unwrap_or_default(),
                },
            ))
        })
        .collect();
    vendetta_agents::agents::harness_tools::desired(mine);
}

/// The plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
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
                library: report.library,
                plugin: PluginState::Running,
                registrations: registrations(),
            }
        }
        None => ToolsState {
            registrations: registrations(),
            ..ToolsState::default()
        },
    }
}

fn registrations() -> Vec<ToolsRegistration> {
    vendetta_agents::agents::harness_tools::status()
        .into_iter()
        .map(|outcome| ToolsRegistration {
            target: outcome.target,
            harness: outcome.harness,
            state: outcome.state.to_owned(),
            how: outcome.how,
            paths: outcome.paths,
            clashes: outcome.clashes.into_iter().map(|skip| skip.name).collect(),
            error: Some(outcome.error).filter(|error| !error.is_empty()),
        })
        .collect()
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
    let client = vendetta_protocol_rt::worker("tools-status")?;
    let status = client.call("tools_status", json!({}))?;
    // A sandbox's worker has no picks to list; its registrations still show.
    let sources = client
        .call("sharing_sources", json!({"kind": "mcp", "to": "everyone"}))
        .unwrap_or_else(|_| json!({"items": []}));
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
            "The tools plugin is not running: it is on unless [plugins.tools] is disabled (`enabled = false`).\n",
        );
        return out;
    }
    let library = &status["library"];
    out.push_str(&format!(
        "Tools plugin: running, library {}\n",
        match (library["revision"].as_u64(), library["connected"] == true) {
            (Some(revision), true) => format!("at revision {revision}"),
            (Some(revision), false) => format!("at revision {revision}, the library is away"),
            (None, _) => "not heard yet".to_owned(),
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
    out.push_str("Harnesses:\n");
    let registrations = status["registrations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if registrations.is_empty() {
        out.push_str("  none\n");
    }
    for entry in registrations {
        let mut line = format!(
            "  {:<8} {:<20} {}",
            entry["harness"].as_str().unwrap_or_default(),
            entry["target"].as_str().unwrap_or_default(),
            entry["state"].as_str().unwrap_or_default()
        );
        if let Some(how) = entry["how"].as_str().filter(|how| !how.is_empty()) {
            line.push_str(&format!(", {how}"));
        }
        let clashes: Vec<&str> = entry["clashes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !clashes.is_empty() {
            line.push_str(&format!(", yours kept: {}", clashes.join(", ")));
        }
        if let Some(error) = entry["error"].as_str() {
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
        let status = json!({"plugin": "running", "library": {"revision": 7, "connected": true}, "targets": [
            {"id": "sandbox:shop", "state": "ready", "error": null, "mcp_in_use": {"web": 2, "stand": 0}}]});
        let sources = json!({"items": [{"title": "web", "state": "ok"},
                                       {"title": "broken", "state": "failed", "reason": "Couldn't start"}]});
        let text = describe(&status, &sources);
        assert!(text.contains("library at revision 7"), "{text}");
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
    fn a_refused_registration_shows_its_reason_with_both_folders() {
        let why = "refused: this worker's state folder is /data/state/vendetta, and it is not the home's default, \
                   so it may not change the home's harness configs";
        let status = json!({"plugin": "running", "library": {}, "targets": [], "registrations": [
            {"harness": "claude", "target": "host", "state": "error", "error": why}]});
        let text = describe(&status, &json!({}));
        assert!(
            text.contains("claude")
                && text.contains("error")
                && text.contains("/data/state/vendetta"),
            "{text}"
        );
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

    #[test]
    fn the_status_lists_each_harness_registration() {
        let status = json!({"plugin": "running", "library": {}, "targets": [], "registrations": [
            {"target": "agents", "harness": "omp", "state": "registered", "how": "skills.customDirectories", "clashes": ["pass"]},
            {"target": "agents", "harness": "codex", "state": "error", "how": "", "clashes": [], "error": "config.toml is not TOML"}]});
        let text = describe(&status, &json!({"items": []}));
        assert!(
            text.contains("omp")
                && text.contains("skills.customDirectories")
                && text.contains("yours kept: pass"),
            "{text}"
        );
        assert!(
            text.contains("codex") && text.contains("(config.toml is not TOML)"),
            "{text}"
        );
    }
}
