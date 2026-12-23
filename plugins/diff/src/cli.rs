//! `vendetta diff …` (`vendetta-diff cli …`): asks the running plugin through
//! the worker's `plugin_call`, which tells it which agent asks, and prints
//! the answer for a person or, with `--json`, as it came.

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use vendetta_protocol::rpc::plugins::COMMAND_ANSWER_TIME;

#[derive(Parser)]
#[command(
    name = "vendetta diff",
    bin_name = "vendetta diff",
    about = "Changes: your committed work on a branch, for the owner to read and mark in the apps"
)]
struct Diff {
    /// Vendetta's config file, as `vendetta` was given it.
    #[arg(long, global = true, hide = true)]
    config: Option<PathBuf>,
    /// The tmux socket `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    socket: Option<String>,
    /// The tmux client `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    client: Option<String>,
    /// Print the plugin's answer as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open a change for this work tree's branch: it follows every commit.
    Open {
        /// What the change does, in a few words.
        title: String,
        /// The branch it is against: default origin/HEAD's, else main, else master.
        #[arg(long)]
        base: Option<String>,
        /// Another branch than the one checked out.
        #[arg(long)]
        branch: Option<String>,
        /// Fixed commits FROM..TO instead of a branch, such as work on the base itself.
        #[arg(long)]
        range: Option<String>,
        /// The owner only: the agent (conversation key) it is for.
        #[arg(long)]
        agent: Option<String>,
    },
    /// Read a change's branch now; optionally rename it.
    Update {
        /// The change (default: your open one).
        id: Option<String>,
        /// A new title.
        #[arg(long)]
        title: Option<String>,
    },
    /// Your changes; `--team` your members' too.
    List {
        /// Your members' changes too.
        #[arg(long)]
        team: bool,
        /// Every change (the owner's default).
        #[arg(long)]
        all: bool,
    },
    /// A change's revisions, merged state, and the owner's comments, numbered.
    Show {
        /// The change (default: your open one).
        id: Option<String>,
    },
    /// Mark the owner's comments dealt with, by their numbers in `show`.
    Addressed {
        /// The change.
        id: String,
        /// The comments' numbers.
        numbers: Vec<u64>,
        /// Every open comment.
        #[arg(long)]
        all: bool,
    },
    /// Close a change you abandon; it stays browsable.
    Close {
        /// The change (default: your open one).
        id: Option<String>,
    },
    /// The owner only, from their own shell: remove a change and its revisions.
    Forget {
        /// The change.
        id: String,
    },
}

/// Runs `vendetta diff` with `args` (what followed `cli`).
pub fn run(args: Vec<String>) -> Result<()> {
    let diff = Diff::parse_from(std::iter::once("vendetta diff".to_owned()).chain(args));
    let (action, args) = match &diff.command {
        Command::Open {
            title,
            base,
            branch,
            range,
            agent,
        } => (
            "open",
            json!({"title": title, "base": base, "branch": branch, "range": range, "agent": agent,
                "cwd": std::env::current_dir().ok()}),
        ),
        Command::Update { id, title } => ("update", json!({"id": id, "title": title})),
        Command::List { team, all } => ("list", json!({"team": team, "all": all})),
        Command::Show { id } => ("show", json!({"id": id})),
        Command::Addressed { id, numbers, all } => (
            "addressed",
            json!({"id": id, "comments": numbers, "all": all}),
        ),
        Command::Close { id } => ("close", json!({"id": id})),
        Command::Forget { id } => ("forget", json!({"id": id})),
    };
    let args = without_nulls(args);
    let client = vendetta_protocol_rt::worker("vendetta-diff-cli")?;
    let answer = client.call_timeout(
        "plugin_call",
        json!({"plugin": "diff", "action": action, "args": args}),
        COMMAND_ANSWER_TIME,
    )?;
    if diff.json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    } else {
        print!("{}", words(action, &answer));
    }
    Ok(())
}

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect())
        }
        other => other,
    }
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

/// One change in a line or two.
fn line(change: &Value) -> String {
    let merged = change["merged"]
        .as_str()
        .map(|how| format!(" ({how})"))
        .unwrap_or_default();
    let comments = change["open_comments"].as_u64().unwrap_or(0);
    format!(
        "{}  {}{merged}  {}\n  {} → {}, r{}, {} commits, +{} −{}{}\n  {}\n",
        text(change, "id"),
        text(change, "state"),
        text(change, "title"),
        change["branch"].as_str().unwrap_or("fixed range"),
        text(change, "base"),
        change["revision"].as_u64().unwrap_or(0),
        change["commits"].as_u64().unwrap_or(0),
        change["add"].as_u64().unwrap_or(0),
        change["del"].as_u64().unwrap_or(0),
        if comments > 0 {
            format!(", {comments} open comments")
        } else {
            String::new()
        },
        text(change, "link"),
    )
}

/// The plugin's answer, worded.
fn words(action: &str, answer: &Value) -> String {
    match action {
        "list" => {
            let changes = answer["changes"].as_array().cloned().unwrap_or_default();
            if changes.is_empty() {
                return "No changes\n".into();
            }
            changes.iter().map(line).collect()
        }
        "show" => {
            let mut out = line(answer);
            for revision in answer["revisions"].as_array().into_iter().flatten() {
                out.push_str(&format!("r{}:\n", revision["n"].as_u64().unwrap_or(0)));
                for commit in revision["commits"].as_array().into_iter().flatten() {
                    let sha = text(commit, "sha");
                    out.push_str(&format!(
                        "  {} {}\n",
                        &sha[..sha.len().min(8)],
                        text(commit, "subject")
                    ));
                }
            }
            let comments = answer["comments"].as_array().cloned().unwrap_or_default();
            if !comments.is_empty() {
                out.push_str("Comments:\n");
            }
            for comment in comments {
                let place = match (comment["side"].as_str(), comment["line"].as_u64()) {
                    (Some(side), Some(line)) => format!(" {side} {line}"),
                    _ => String::new(),
                };
                out.push_str(&format!(
                    "  {}. [{}] r{} {}{place}: {}\n",
                    comment["number"].as_u64().unwrap_or(0),
                    text(&comment, "state"),
                    comment["revision"].as_u64().unwrap_or(0),
                    text(&comment, "path"),
                    comment["note"]
                        .as_str()
                        .unwrap_or("(no longer in the chat's recent history)"),
                ));
            }
            out
        }
        "addressed" => format!(
            "{} comments addressed on {}\n",
            answer["addressed"].as_u64().unwrap_or(0),
            text(answer, "id")
        ),
        "forget" => format!("Forgot {}\n", text(answer, "id")),
        "open" => format!("Opened {}", line(answer)),
        _ => line(answer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_read_as_lines() {
        let change = json!({"id": "ab12cd34", "state": "open", "title": "Retry", "branch": "retry",
            "base": "main", "revision": 2, "commits": 3, "add": 10, "del": 2, "open_comments": 1,
            "link": "vendetta://page/diff/change-ab12cd34"});
        let out = words("open", &change);
        assert!(out.starts_with("Opened ab12cd34  open  Retry\n  retry → main, r2, 3 commits, +10 −2, 1 open comments"), "{out}");
        assert!(out.ends_with("vendetta://page/diff/change-ab12cd34\n"));
        let mut shown = change.clone();
        shown["comments"] = json!([{"number": 1, "state": "open", "revision": 2, "path": "a.rs",
            "side": "new", "line": 4, "note": "Use the config"}]);
        assert!(words("show", &shown).contains("  1. [open] r2 a.rs new 4: Use the config\n"));
        assert_eq!(words("list", &json!({"changes": []})), "No changes\n");
        assert_eq!(
            without_nulls(json!({"id": null, "all": true})),
            json!({"all": true})
        );
    }
}
