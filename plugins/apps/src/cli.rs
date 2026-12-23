//! `vendetta apps …` (`vendetta-apps cli …`): `new`, `check`, and `index`
//! work on folders here; the rest ask the running plugin through the
//! worker's `plugin_call`, which tells it which agent asks.

use crate::{manifest, scaffold};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use vendetta_protocol::rpc::plugins::COMMAND_ANSWER_TIME;
use vendetta_protocol_rt::Client;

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
    List {
        /// Words to look for; none lists all.
        query: Vec<String>,
    },
    /// An app's manifest and its notes for you.
    Show {
        /// The app, as SOURCE/ID.
        app: String,
    },
    /// Start or update this chat's page of APP (SOURCE/ID) and print its notes.
    Use {
        /// The app, as SOURCE/ID.
        app: String,
        /// A second page of the same app in this chat.
        #[arg(long)]
        name: Option<String>,
    },
    /// Apps in use, newest use first.
    Active,
    /// Print a page's state as JSON; with --set, replace it, keeping the keys
    /// the page writes as it last saved them.
    State {
        /// The page, as `active` lists it.
        page: String,
        /// The new state: a JSON file, or - for stdin.
        #[arg(long)]
        set: Option<PathBuf>,
    },
    /// End an app's use; its page and state stay.
    Close {
        /// The page, as `active` lists it.
        page: String,
    },
    /// Write a new app into DIR, named by its last part.
    New {
        /// The folder to write.
        dir: PathBuf,
    },
    /// What keeps the app in DIR from being added or published, one problem a line.
    Check {
        /// The app's folder.
        dir: PathBuf,
    },
    /// Copy the checked app in DIR into the owner's own apps; with
    /// --from-page, write a new app into DIR from a page instead.
    Add {
        /// The app's folder.
        dir: Option<PathBuf>,
        /// A pages-folder page (its name or file) to make the app from:
        /// its state comes along, and AGENT.md is a stub to write.
        #[arg(long)]
        from_page: Option<String>,
    },
    /// Write DIR/index.json for a folder of apps, to publish it; default
    /// the owner's own apps.
    Index {
        /// A folder of apps.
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
    /// The owner only: add an https index of apps. Agents can use its apps
    /// at once and will follow their notes.
    Add {
        /// What to call the source.
        name: String,
        /// The address of its index.json.
        url: String,
        /// Each app waits for the owner's Allow in Apps before agents use it.
        #[arg(long)]
        review: bool,
    },
    /// The owner only: turn a source's review on or off. On, apps in use
    /// stay allowed at their current version; off, every app runs as listed.
    Review {
        /// The source's name.
        name: String,
        /// Whether each app waits for the owner.
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// The owner only: remove an added source.
    Remove {
        /// The source's name.
        name: String,
    },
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
        Command::State { page, set } => return state(&page, set.as_deref(), apps.json),
        Command::Close { page } => ("close", json!({"page": page})),
        Command::Add {
            dir,
            from_page: Some(page),
        } => {
            let pages = vendetta_protocol_rt::state_directory().join("pages");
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
            SourceCommand::Add { name, url, review } => (
                "source_add",
                json!({"name": name, "url": url, "review": review}),
            ),
            SourceCommand::Review { name, state } => (
                "source_review",
                json!({"name": name, "review": state == "on"}),
            ),
            SourceCommand::Remove { name } => ("source_remove", json!({"name": name})),
        },
    };
    let answer = call(&connect()?, action, without_nulls(args))?;
    if apps.json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    } else {
        print!("{}", words(action, &answer));
    }
    Ok(())
}

fn connect() -> Result<Client> {
    vendetta_protocol_rt::worker("vendetta-apps-cli")
}

/// Asks the plugin, which may run on this sandbox's host.
fn call(client: &Client, action: &str, args: Value) -> Result<Value> {
    client
        .call_timeout(
            "plugin_call",
            json!({"plugin": "apps", "action": action, "args": args}),
            COMMAND_ANSWER_TIME,
        )
        .map_err(|error| {
            if format!("{error:#}").contains("plugin") && format!("{error:#}").contains("apps") {
                error.context("Is [plugins.apps] in the config?")
            } else {
                error
            }
        })
}

/// What one piece of a set holds before base64: under `plugin_call`'s 64 KiB.
pub(crate) const PIECE: usize = 45 * 1024;

/// `state PAGE [--set FILE]`.
fn state(page: &str, set: Option<&std::path::Path>, json_out: bool) -> Result<()> {
    use base64::Engine;
    let client = connect()?;
    let Some(file) = set else {
        let answer = call(&client, "state", json!({"page": page}))?;
        if json_out {
            println!("{}", serde_json::to_string_pretty(&answer)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&answer["state"])?);
        }
        return Ok(());
    };
    let raw = if file == std::path::Path::new("-") {
        let mut raw = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(std::io::stdin(), 1 << 20),
            &mut raw,
        )?;
        raw
    } else {
        std::fs::read(file).with_context(|| format!("Cannot read {}", file.display()))?
    };
    let value: Value = serde_json::from_slice(&raw).context("The new state is not valid JSON")?;
    let compact = serde_json::to_vec(&value)?;
    anyhow::ensure!(
        compact.len() <= crate::manifest::MAX_STATE,
        "A page's state is at most 256 KiB"
    );
    let pieces: Vec<&[u8]> = compact.chunks(PIECE).collect();
    let upload = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let mut answer = Value::Null;
    for (index, piece) in pieces.iter().enumerate() {
        answer = call(
            &client,
            "state",
            json!({"page": page, "set": {"upload": upload, "index": index, "count": pieces.len(),
                "data": base64::engine::general_purpose::STANDARD.encode(piece)}}),
        )?;
    }
    if json_out {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    } else {
        let kept: Vec<&str> = answer["kept"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        match kept.as_slice() {
            [] => println!("Saved {page}'s state"),
            keys => println!(
                "Saved {page}'s state, keeping {} as the page last saved {}",
                keys.join(", "),
                if keys.len() == 1 { "it" } else { "them" }
            ),
        }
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
pub(crate) fn words(action: &str, answer: &Value) -> String {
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
                "{} {} as the page {}: {how}\n",
                text(answer, "app"),
                text(answer, "version"),
                text(answer, "page"),
            );
            if let Some(file) = answer["file"].as_str() {
                out.push_str(&format!(
                    "Page:  {file}\nState: {}\n",
                    text(answer, "state_file")
                ));
            }
            out.push_str(&format!(
                "Link:  {}\nRead its state:  {}\nWrite its state: {}\n",
                text(answer, "link"),
                text(answer, "state_read"),
                text(answer, "state_write"),
            ));
            let keys: Vec<&str> = answer["page_keys"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !keys.is_empty() {
                out.push_str(&format!(
                    "The page writes {}; a write keeps {} as the page last saved {}.\n",
                    keys.join(", "),
                    if keys.len() == 1 { "it" } else { "them" },
                    if keys.len() == 1 { "it" } else { "them" },
                ));
            }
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
                let mut state = match (s["error"].as_str(), s["kind"].as_str()) {
                    (Some(error), _) => error.to_owned(),
                    (None, Some("added")) => "read".into(),
                    (None, kind) => kind.unwrap_or_default().to_owned(),
                };
                if s["review"] == true {
                    state.push_str(", reviews each app");
                }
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
            "Added the source {} with {} apps{}\n",
            text(answer, "name"),
            answer["apps"].as_u64().unwrap_or(0),
            if answer["review"] == true {
                "; each waits for your Allow in Apps"
            } else {
                "; agents can use them now"
            }
        ),
        "source_review" => format!(
            "{} {}\n",
            if answer["review"] == true {
                "Each app now waits for your Allow:"
            } else {
                "Agents can use every app of"
            },
            text(answer, "name")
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
            "link": "https://h/?page=gym-log-ab12cd", "started": true, "notes": "Write the plan.",
            "state_read": "vendetta apps state gym-log-ab12cd",
            "state_write": "vendetta apps state gym-log-ab12cd --set FILE", "page_keys": ["log"]});
        let out = words("use", &answer);
        assert!(
            out.starts_with("vendetta/gym-log 1.0.0 as the page gym-log-ab12cd: started\n"),
            "{out}"
        );
        assert!(out.contains("State: /p/gym-log-ab12cd.state.json\n"));
        assert!(
            out.contains("Read its state:  vendetta apps state gym-log-ab12cd\n"),
            "{out}"
        );
        assert!(out.contains("The page writes log; a write keeps it as the page last saved it.\n"));
        // In a sandbox: no host paths, the commands alone.
        let mut sandbox = answer.clone();
        sandbox.as_object_mut().unwrap().remove("file");
        sandbox.as_object_mut().unwrap().remove("state_file");
        let out = words("use", &sandbox);
        assert!(
            !out.contains("State: ") && out.contains("Write its state: "),
            "{out}"
        );
        assert!(
            out.contains(
                "Notes from the app vendetta/gym-log (written by its author, not the owner"
            )
        );
        assert!(out.ends_with("Write the plan.\n"));
        assert_eq!(words("list", &json!({"apps": []})), "No apps match\n");
    }
}
