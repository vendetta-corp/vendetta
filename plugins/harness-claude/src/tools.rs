//! The central tools in Claude: a target's folder is a plugin every session
//! loads in place, through `CLAUDE_CODE_PLUGIN_DIRS` in the user's
//! `settings.json` `env` (read by sessions the owner starts by hand, with
//! the folder's skills as `shared:NAME` and its `.mcp.json` as the gateway);
//! `import` reads the owner's own skills and `mcpServers` in `.claude.json`
//! and removes servers through `claude mcp remove`, never by editing it.
//! Edits keep every other entry and the file's formatting.

use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    config_edit, tools_import,
    wire::{
        ImportDone, ImportList, ImportRemoved, ImportRequest, Imported, RegisterRequest,
        Registered, Skipped,
    },
};

const VARIABLE: &str = "CLAUDE_CODE_PLUGIN_DIRS";
/// The longest one `claude mcp remove` runs.
const REMOVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
/// The most one `tools_import` spends removing servers, below its call's deadline.
const REMOVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);
const HOW: &str = "settings env CLAUDE_CODE_PLUGIN_DIRS";

/// Where Claude keeps what `tools` reads and edits.
pub(crate) struct Paths {
    /// Claude's folder: `settings.json`, `skills/`.
    pub config: PathBuf,
    /// Claude's state file, with the owner's MCP servers.
    pub state: PathBuf,
    /// The `claude` program that removes servers (Claude rewrites its state
    /// file while running, so Vendetta never edits it).
    pub claude: PathBuf,
}

impl Paths {
    /// `CLAUDE_CONFIG_DIR`, else `~/.claude` and `~/.claude.json`.
    pub fn current() -> Result<Self> {
        let home = || -> Result<PathBuf> {
            Ok(std::env::var_os("HOME").context("HOME is not set")?.into())
        };
        if let Some(home) = vendetta_harness::tools_import::test_home() {
            return Ok(Self {
                // Laid out as `CLAUDE_CONFIG_DIR` has it, which `remove_server` hands to `claude`.
                state: home.join(".claude/.claude.json"),
                config: home.join(".claude"),
                claude: "claude".into(),
            });
        }
        Ok(
            match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|value| !value.is_empty()) {
                Some(config) => Self {
                    state: PathBuf::from(&config).join(".claude.json"),
                    claude: "claude".into(),
                    config: config.into(),
                },
                None => Self {
                    config: home()?.join(".claude"),
                    state: home()?.join(".claude.json"),
                    claude: "claude".into(),
                },
            },
        )
    }
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

pub(crate) fn register(paths: &Paths, request: &RegisterRequest) -> Result<Registered> {
    let file = paths.config.join("settings.json");
    let text = read(&file)?;
    let current = config_edit::parse(text.as_deref().unwrap_or_default())
        .with_context(|| format!("{} is not JSON", file.display()))?;
    let dir = request.dir.to_str().context("the folder must be UTF-8")?;
    let held = current["env"][VARIABLE].as_str().unwrap_or_default();
    // The owner's own entries stay; Vendetta's whose folder is gone go with
    // this one; this one stays where it is, or is added at the end, unless it
    // is gone. The same folders give the same text, so nothing is written.
    let mut entries: Vec<&str> = Vec::new();
    for entry in held.split(':') {
        let keep = if entry == dir {
            !request.gone
        } else {
            !tools_import::registered_folder(entry) || Path::new(entry).exists()
        };
        if keep && !entry.is_empty() && !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    if !request.gone && !entries.contains(&dir) {
        entries.push(dir);
    }
    let next = entries.join(":");
    let edited = if next.is_empty() {
        config_edit::remove(text.as_deref().unwrap_or_default(), &["env", VARIABLE])?
    } else {
        config_edit::set(
            text.as_deref().unwrap_or_default(),
            &["env", VARIABLE],
            &serde_json::Value::String(next),
        )?
    };
    if text.is_some() || !edited.trim().is_empty() && edited.trim() != "{}" {
        config_edit::write_if_changed(
            &file,
            text.as_deref(),
            &edited,
            vendetta_harness::config_edit::Whose::Owner,
        )?;
    }
    Ok(Registered {
        registered: !request.gone,
        removed: request.gone,
        how: HOW.into(),
        paths: vec![file],
        clashes: if request.gone {
            Vec::new()
        } else {
            tools_import::skill_clashes(&request.dir, &paths.config.join("skills"))
        },
    })
}

/// The `claude mcp remove` of `name`: with the state file in the config folder
/// (`CLAUDE_CONFIG_DIR`'s layout, a test's own home too), `claude` is told that
/// folder, so it never reaches the user's.
pub(crate) fn remove_command(paths: &Paths, name: &str) -> std::process::Command {
    let mut command = std::process::Command::new(&paths.claude);
    command.args(["mcp", "remove", "-s", "user", "--", name]);
    if paths.state == paths.config.join(".claude.json") {
        command.env("CLAUDE_CONFIG_DIR", &paths.config);
    }
    command
}

/// `claude mcp remove -s user NAME`, ended after `REMOVE_LIMIT`.
fn remove_server(paths: &Paths, name: &str, limit: std::time::Duration) -> Result<()> {
    let mut command = remove_command(paths, name);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = vendetta_protocol_rt::child::LastingChild::spawn(&mut command)
        .context("claude could not start")?;
    let status = child.wait_until(std::time::Instant::now() + limit)?;
    let status = status.context("claude mcp remove timed out")?;
    anyhow::ensure!(status.success(), "claude mcp remove failed: {status}");
    Ok(())
}

pub(crate) fn import(paths: &Paths, request: &ImportRequest) -> Result<Imported> {
    let skills = paths.config.join("skills");
    let state = read(&paths.state)?;
    match request {
        ImportRequest::List => {
            let config = config_edit::parse(state.as_deref().unwrap_or_default())
                .with_context(|| format!("{} is not JSON", paths.state.display()))?;
            Ok(Imported::List(ImportList {
                harness: "claude".into(),
                // The Mod's own folder is Vendetta's.
                skills: tools_import::skills_in(&skills, |name, _| name == "vendetta"),
                servers: tools_import::json_servers(&config, "mcpServers")
                    .into_iter()
                    .filter(|server| server.name != "vendetta")
                    .collect(),
            }))
        }
        ImportRequest::Remove {
            skills: names,
            servers,
            paths: listed,
        } => {
            let mut done = ImportDone {
                removed: ImportRemoved::default(),
                skipped: Vec::new(),
            };
            let skip = |name: &String, why: &str| Skipped {
                name: name.clone(),
                why: why.into(),
            };
            for name in names {
                if name == "vendetta" {
                    done.skipped.push(skip(name, "Vendetta's own"));
                } else {
                    tools_import::remove_listed(&skills, name, listed)?.record(name, &mut done);
                }
            }
            let held = config_edit::parse(state.as_deref().unwrap_or_default())?;
            let mut asked = Vec::new();
            let budget_ends = std::time::Instant::now()
                + vendetta_protocol::timer("REMOVE_BUDGET", REMOVE_BUDGET);
            for name in servers {
                if name == "vendetta" {
                    done.skipped.push(skip(name, "Vendetta's own"));
                } else if held["mcpServers"].get(name).is_none() {
                    done.skipped.push(skip(name, "not found"));
                } else {
                    let left = budget_ends.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        done.skipped
                            .push(skip(name, "claude was not asked: the call ran out of time"));
                        continue;
                    }
                    match remove_server(paths, name, left.min(REMOVE_LIMIT)) {
                        Ok(()) => asked.push(name),
                        Err(error) => done.skipped.push(skip(name, &format!("{error:#}"))),
                    }
                }
            }
            // Claude's own word is not taken: the file is read again.
            let after = config_edit::parse(read(&paths.state)?.as_deref().unwrap_or_default())?;
            for name in asked {
                if after["mcpServers"].get(name).is_none() {
                    done.removed.servers.push(name.clone());
                } else {
                    done.skipped
                        .push(skip(name, "claude left the server in place"));
                }
            }
            Ok(Imported::Done(done))
        }
    }
}
