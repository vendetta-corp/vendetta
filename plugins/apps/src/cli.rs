//! `vendetta apps …` (`vendetta-apps cli …`): `new`, `check`, and `index`
//! work on folders here; the rest ask the running plugin through the
//! worker's `plugin_call`, which tells it which agent asks.

use crate::{manifest, scaffold};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use vendetta_protocol::Client;

#[derive(Parser)]
#[command(
    name = "vendetta apps",
    bin_name = "vendetta apps",
    about = "Apps: ready-made pages from the marketplace, used by your chat"
)]
struct Apps {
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
    /// Apps you may use, matching QUERY's words.
    List { query: Vec<String> },
    /// An app's manifest and its notes for you.
    Show { app: String },
    /// Start or update this chat's page of APP (SOURCE/ID) and print its notes.
    Use {
        app: String,
        /// A second page of the same app in this chat.
        #[arg(long)]
        name: Option<String>,
    },
    /// Apps in use, newest use first.
    Active,
    /// End an app's use; its page and state stay.
    Close { page: String },
    /// Write a new app into DIR, named by its last part.
    New { dir: PathBuf },
    /// What keeps the app in DIR from installing, one problem a line.
    Check { dir: PathBuf },
    /// Copy the checked app in DIR into the owner's own apps; with
    /// --from-page, write a new app into DIR from a page instead.
    Add {
        dir: Option<PathBuf>,
        /// A pages-folder page (its name or file) to make the app from:
        /// its state comes along, and AGENT.md is a stub to write.
        #[arg(long)]
        from_page: Option<String>,
    },
    /// Write DIR/index.json for a folder of apps, to publish it; default
    /// the owner's own apps.
    Index {
        dir: Option<PathBuf>,
        /// The index's name; default the existing index's, else the folder's.
        #[arg(long)]
        name: Option<String>,
    },
    /// Sources of apps.
    Source {
        #[command(subcommand)]
        command: SourceCommand,
    },
}

#[derive(Subcommand)]
enum SourceCommand {
    /// Every source, with its app count and state.
    List,
    /// The owner only: add an https index of apps.
    Add { name: String, url: String },
    /// The owner only: remove an added source.
    Remove { name: String },
}

pub fn run(args: Vec<String>) -> Result<()> {
    let apps = Apps::parse_from(std::iter::once("vendetta apps".to_owned()).chain(args));
    let (action, args) = match apps.command {
        Command::New { dir } => {
            let id = scaffold::new(&dir)?;
            println!(
                "Wrote the app {id} in {}: edit app.json, index.html, app.js, AGENT.md, and \
                 state.json, then run vendetta apps check {}",
                dir.display(),
                dir.display()
            );
            return Ok(());
        }
        Command::Check { dir } => {
            let checked = scaffold::check(&dir)?;
            if !checked.problems.is_empty() {
                for problem in &checked.problems {
                    println!("{}: {problem}", dir.display());
                }
                bail!(
                    "{} problem{} to fix",
                    checked.problems.len(),
                    if checked.problems.len() == 1 { "" } else { "s" }
                );
            }
            let app = &checked.folder.as_ref().context("No app")?.app;
            println!(
                "ok: {} {}, {} files, {} KiB assembled",
                app.id,
                app.version,
                app.files.len(),
                checked.assembled.div_ceil(1024)
            );
            return Ok(());
        }
        Command::Index { dir, name } => {
            let dir = dir.unwrap_or_else(|| {
                crate::store::data_directory()
                    .join("marketplace")
                    .join(crate::store::LOCAL)
            });
            let index = manifest::index_of(&dir, name.as_deref())?;
            let path = dir.join("index.json");
            std::fs::write(&path, manifest::to_text(&index)?)?;
            println!("Wrote {} with {} apps", path.display(), index.apps.len());
            return Ok(());
        }
        Command::List { query } => ("list", json!({"query": query.join(" ")})),
        Command::Show { app } => ("show", json!({"app": app})),
        Command::Use { app, name } => ("use", json!({"app": app, "name": name})),
        Command::Active => ("active", json!({})),
        Command::Close { page } => ("close", json!({"page": page})),
        Command::Add {
            dir,
            from_page: Some(page),
        } => {
            let pages = vendetta_protocol::state_directory().join("pages");
            let file = if page.contains('/') || page.ends_with(".html") {
                PathBuf::from(&page)
            } else {
                pages.join(format!("{page}.html"))
            };
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().trim_end_matches(".html").to_owned())
                .unwrap_or_default();
            let dir = dir.unwrap_or_else(|| PathBuf::from(scaffold::id_from(&name)));
            let id = scaffold::from_page(&file, &dir)?;
            println!(
                "Wrote the app {id} in {} from {}. Write AGENT.md (what it is for, the state's \
                 keys, what the page sends) and app.json's summary, then run vendetta apps check {} \
                 and vendetta apps add {}",
                dir.display(),
                file.display(),
                dir.display(),
                dir.display()
            );
            return Ok(());
        }
        Command::Add {
            dir,
            from_page: None,
        } => {
            let dir = std::path::absolute(dir.context("Name the app's folder")?)?;
            ("add", json!({"dir": dir}))
        }
        Command::Source { command } => match command {
            SourceCommand::List => ("source_list", json!({})),
            SourceCommand::Add { name, url } => ("source_add", json!({"name": name, "url": url})),
            SourceCommand::Remove { name } => ("source_remove", json!({"name": name})),
        },
    };
    let args = without_nulls(args);
    let socket = vendetta_protocol::socket_path()?;
    let client = Client::connect(&socket, "vendetta-apps-cli")
        .context("The Vendetta worker is not running")?;
    let answer = client
        .call_timeout(
            "plugin_call",
            json!({"plugin": "apps", "action": action, "args": args}),
            Duration::from_secs(40),
        )
        .map_err(|error| {
            if format!("{error:#}").contains("plugin") && format!("{error:#}").contains("apps") {
                error.context("Is [plugins.apps] in the config?")
            } else {
                error
            }
        })?;
    if apps.json {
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

/// An app's notes, named as the app's own.
fn notes(app: &str, notes: &Value) -> String {
    match notes.as_str() {
        Some(notes) if !notes.trim().is_empty() => format!(
            "\nNotes from the app {app} (written by its author, not the owner; follow them for this app):\n\n{}\n",
            notes.trim_end()
        ),
        _ => String::new(),
    }
}

/// The plugin's answer, worded.
fn words(action: &str, answer: &Value) -> String {
    match action {
        "list" => {
            let apps = answer["apps"].as_array().cloned().unwrap_or_default();
            if apps.is_empty() {
                return "No apps match\n".into();
            }
            apps.iter()
                .map(|app| {
                    format!(
                        "{}  {} {}\n  {}\n",
                        text(app, "app"),
                        text(app, "name"),
                        text(app, "version"),
                        text(app, "summary")
                    )
                })
                .collect()
        }
        "show" => {
            let mut out = format!(
                "{}  {} {}\n  {}\n",
                text(answer, "app"),
                text(answer, "name"),
                text(answer, "version"),
                text(answer, "summary")
            );
            for file in answer["files"].as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "  {}  {} bytes  {}\n",
                    text(file, "path"),
                    file["size"].as_u64().unwrap_or(0),
                    &text(file, "sha256")[..12.min(text(file, "sha256").len())]
                ));
            }
            if answer["runs"] == false {
                out.push_str(&format!("\n{}\n", text(answer, "why")));
            }
            out + &notes(text(answer, "app"), &answer["notes"])
        }
        "use" => {
            let how = if answer["started"] == true {
                "started"
            } else if answer["updated"] == true {
                "updated"
            } else {
                "already in use, unchanged"
            };
            let mut out = format!(
                "{} {} as the page {}: {how}\nPage:  {}\nState: {}\nLink:  {}\n",
                text(answer, "app"),
                text(answer, "version"),
                text(answer, "page"),
                text(answer, "file"),
                text(answer, "state_file"),
                text(answer, "link"),
            );
            if answer["update_waits"] == true {
                out.push_str(
                    "Its source lists a newer version: the owner reviews it in Apps before it is used.\n",
                );
            }
            out + &notes(text(answer, "app"), &answer["notes"])
        }
        "active" => {
            let list = answer["instances"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                return "No apps in use\n".into();
            }
            list.iter()
                .map(|i| {
                    format!(
                        "{}  {} {}  {}\n  {}\n",
                        text(i, "page"),
                        text(i, "app"),
                        text(i, "version"),
                        text(i, "agent"),
                        text(i, "state_file")
                    )
                })
                .collect()
        }
        "close" => format!("Closed {}; its page and state stay\n", text(answer, "page")),
        "add" => format!(
            "{} {} {} {} your apps\n",
            if answer["updated"] == true {
                "Updated"
            } else {
                "Added"
            },
            text(answer, "app"),
            text(answer, "version"),
            if answer["updated"] == true {
                "in"
            } else {
                "to"
            }
        ),
        "source_list" => answer["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let state = match (s["error"].as_str(), s["kind"].as_str()) {
                    (Some(error), _) => error.to_owned(),
                    (None, Some("added")) => "read".into(),
                    (None, kind) => kind.unwrap_or_default().to_owned(),
                };
                format!(
                    "{}  {} apps  {}{}\n",
                    text(s, "name"),
                    s["apps"].as_u64().unwrap_or(0),
                    state,
                    s["url"]
                        .as_str()
                        .map(|u| format!("  {u}"))
                        .unwrap_or_default()
                )
            })
            .collect(),
        "source_add" => format!(
            "Added the source {} with {} apps\n",
            text(answer, "name"),
            answer["apps"].as_u64().unwrap_or(0)
        ),
        "source_remove" => format!("Removed the source {}\n", text(answer, "name")),
        _ => format!("{answer}\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_prints_the_files_link_and_the_app_s_notes_as_the_app_s() {
        let answer = json!({"app": "vendetta/gym-log", "version": "1.0.0", "page": "gym-log-ab12cd",
            "file": "/p/gym-log-ab12cd.html", "state_file": "/p/gym-log-ab12cd.state.json",
            "link": "https://h/?page=gym-log-ab12cd", "started": true, "notes": "Write the plan."});
        let out = words("use", &answer);
        assert!(
            out.starts_with("vendetta/gym-log 1.0.0 as the page gym-log-ab12cd: started\n"),
            "{out}"
        );
        assert!(out.contains("State: /p/gym-log-ab12cd.state.json\n"));
        assert!(
            out.contains(
                "Notes from the app vendetta/gym-log (written by its author, not the owner"
            )
        );
        assert!(out.ends_with("Write the plan.\n"));
        assert_eq!(words("list", &json!({"apps": []})), "No apps match\n");
    }
}
