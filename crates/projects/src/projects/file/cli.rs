//! `vendetta project` CLI subcommands (`status`, `check`, `adopt`) and rendering.

use super::canonical;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Project files Vendetta found, and each declared agent's state. Trust a
    /// project, or start a paused or failed agent, from the chooser or the
    /// Vendetta app: only the owner may, and a shell cannot prove it is them.
    Status,
    /// Check a vendetta.toml as written, before it is committed: prints
    /// `{path, error}`, error null when it checks, and exits 1 when not.
    /// Trust is not looked at. Harness integrations run it after an agent
    /// writes one.
    Check {
        /// The vendetta.toml to check.
        path: PathBuf,
    },
    /// Bind a declared agent to one already running its work, so trusting
    /// the project starts none beside it. Only the owner, from a terminal
    /// they see. AGENT is its conversation or process key (`vendetta agent list`).
    Adopt {
        /// The project's folder, as `vendetta project status` shows it.
        folder: String,
        /// The declared agent's id in vendetta.toml.
        id: String,
        /// The running agent, by key.
        agent: String,
        /// The worker that runs the file, as `vendetta project status` names
        /// it: needed where several run one in that folder.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
}

pub fn command(command: Command) -> Result<()> {
    let client = vendetta_protocol_rt::worker("project")?;
    match command {
        Command::Status => {
            let value = client.call("project_files", json!({}))?;
            print!("{}", render(&value));
        }
        Command::Check { path } => {
            let path = std::path::absolute(&path)?;
            let value = client.call("check_project_file", json!({ "path": path }))?;
            println!("{value}");
            if !value["error"].is_null() {
                std::process::exit(1);
            }
        }
        Command::Adopt {
            folder,
            id,
            agent,
            at,
        } => {
            let ask = |method: &str, params: Value| client.call(method, params);
            let adopted = adopt(&ask, &folder, at.as_deref(), &id, &agent)?;
            println!("{}", serde_json::to_string_pretty(&adopted)?);
        }
    }
    Ok(())
}

/// Binds declared agent `id` of the file in `folder` to `agent`, by the hash
/// the file is listed with. The worker is named only as the owner did: it is
/// the asked worker that refuses a folder several run a file in, or one a
/// silent worker may.
pub(super) fn adopt(
    ask: &dyn Fn(&str, Value) -> Result<Value>,
    folder: &str,
    at: Option<&str>,
    id: &str,
    agent: &str,
) -> Result<Value> {
    let files = ask("project_files", json!({}))?;
    let files = files["files"].as_array().cloned().unwrap_or_default();
    let of = |folder: &str| {
        files.iter().find(|file| {
            file["folder"] == folder && at.is_none_or(|worker| file["worker"] == worker)
        })
    };
    // As listed, which may be another worker's folder, else a path here.
    let here = canonical(folder).unwrap_or_else(|_| folder.to_owned());
    let file = of(folder).or_else(|| of(&here));
    let mut params = json!({"folder": file.map_or(json!(here), |file| file["folder"].clone()),
        "id": id, "agent": agent,
        "hash": file.map_or(json!(""), |file| file["hash"].clone())});
    if let Some(worker) = at {
        params["at"] = json!(worker);
    }
    let adopted = ask("adopt_declared", params);
    match file {
        Some(_) => adopted,
        None => adopted.with_context(|| {
            format!(
                "Vendetta has found no vendetta.toml in {folder}{}",
                at.map(|worker| format!(" on {worker}")).unwrap_or_default()
            )
        }),
    }
}

fn render(value: &Value) -> String {
    let mut out = String::new();
    let files = value["files"].as_array().cloned().unwrap_or_default();
    if files.is_empty() {
        out.push_str("No project files found.\n");
    }
    for file in files {
        let state = match file["state"].as_str() {
            Some("untrusted") => "waiting for trust: trust it from the chooser or the Vendetta app",
            Some("invalid") => "invalid",
            _ => "trusted",
        };
        let on = file["worker"]
            .as_str()
            .map(|worker| format!(" on {worker}"));
        out.push_str(&format!(
            "{}{} ({}): {state}\n",
            file["folder"].as_str().unwrap_or_default(),
            on.unwrap_or_default(),
            file["project"].as_str().unwrap_or_default()
        ));
        if let Some(error) = file["error"].as_str() {
            out.push_str(&format!("  error: {error}\n"));
        }
        if let Some(note) = file["note"].as_str() {
            out.push_str(&format!("  note: {note}\n"));
        }
        for agent in file["agents"].as_array().into_iter().flatten() {
            let state = match agent["state"].as_str().unwrap_or_default() {
                "untrusted" => "waiting for trust",
                "awaiting_approval" => "awaiting approval",
                "idle_stopped" => "stopped while idle",
                other => other,
            };
            out.push_str(&format!(
                "  agent {}{}: {state}",
                agent["id"].as_str().unwrap_or_default(),
                agent["name"]
                    .as_str()
                    .map(|name| format!(" ({name})"))
                    .unwrap_or_default(),
            ));
            if let Some(reason) = agent["reason"].as_str() {
                out.push_str(&format!(", {reason}"));
            }
            out.push('\n');
        }
        let pending: Vec<&str> = file["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "schedule")
            .filter_map(|item| item["id"].as_str())
            .collect();
        for schedule in file["schedules"].as_array().into_iter().flatten() {
            let id = schedule["id"].as_str().unwrap_or_default();
            let waiting = if pending.contains(&id) {
                ": awaiting approval"
            } else {
                ""
            };
            out.push_str(&format!("  schedule {id}{waiting}\n"));
        }
        let waiting_workflows: Vec<&str> = file["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "workflow")
            .filter_map(|item| item["id"].as_str())
            .collect();
        for name in file["workflows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let waiting = if waiting_workflows.contains(&name) {
                ": awaiting approval"
            } else {
                ""
            };
            out.push_str(&format!("  workflow {name}{waiting}\n"));
        }
        if !pending.is_empty()
            || !waiting_workflows.is_empty()
            || file["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|a| a["state"] == "awaiting_approval")
        {
            out.push_str("  approve what it added from the chooser or the Vendetta app\n");
        }
    }
    out
}
