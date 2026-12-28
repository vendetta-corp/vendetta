//! The central tools in OpenCode: Vendetta's plugin adds each registered
//! target's skills and gateway, and reads them again before each prompt, so
//! sessions the owner starts by hand get them too and none needs a restart.
//! This side keeps the list of folders the plugin reads
//! (`plugins/.vendetta/tools.json`); `import` reads the owner's own skills
//! and `mcp` in OpenCode's config. Edits keep every other entry and the
//! file's formatting.

use anyhow::{Context, Result};
use serde_json::{Value, json};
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

const HOW: &str = "Vendetta's OpenCode plugin: skills and mcp.vendetta, at the next prompt";

/// Where `tools_register` and `tools_import` keep their files: OpenCode's config
/// folder, or a test's own home (`VENDETTA_TEST_HARNESS_HOME`). The extension
/// install and OpenCode itself never read the hook.
pub(crate) fn tools_folder() -> Result<PathBuf> {
    match vendetta_harness::tools_import::test_home() {
        Some(home) => Ok(home.join(".config/opencode")),
        None => config_folder(),
    }
}

/// OpenCode's config folder.
pub(crate) fn config_folder() -> Result<PathBuf> {
    Ok(
        if let Some(path) = std::env::var_os("OPENCODE_CONFIG_DIR").filter(|path| !path.is_empty())
        {
            PathBuf::from(path)
        } else if let Some(path) =
            std::env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty())
        {
            PathBuf::from(path).join("opencode")
        } else {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".config/opencode")
        },
    )
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

pub(crate) fn register(config: &Path, request: &RegisterRequest) -> Result<Registered> {
    let file = config.join("plugins/.vendetta/tools.json");
    let held = read(&file)?;
    let dirs: Vec<String> = held
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| {
            value["dirs"].as_array().map(|dirs| {
                dirs.iter()
                    .filter_map(|dir| dir.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
    let dir = request.dir.to_str().context("the folder must be UTF-8")?;
    // This folder stays where it is, so the same folders give the same text.
    let mut kept: Vec<String> = Vec::new();
    for entry in dirs {
        let keep = if entry == dir {
            !request.gone
        } else {
            Path::new(&entry).exists()
        };
        if keep && !kept.contains(&entry) {
            kept.push(entry);
        }
    }
    let mut dirs = kept;
    if !request.gone && !dirs.iter().any(|entry| entry == dir) {
        dirs.push(dir.to_owned());
    }
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&json!({ "dirs": dirs }))?
    );
    if dirs.is_empty() && held.is_none() {
        // Nothing registered, nothing written.
    } else if held.as_deref() != Some(&text) {
        vendetta_harness::config_edit::write_if_changed(
            &file,
            held.as_deref(),
            &text,
            vendetta_harness::config_edit::Whose::Vendetta,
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
            tools_import::skill_clashes(&request.dir, &config.join("skills"))
        },
    })
}

/// The config file that holds `mcp`: `opencode.jsonc`, else `opencode.json`.
fn config_file(config: &Path) -> PathBuf {
    let jsonc = config.join("opencode.jsonc");
    if jsonc.exists() {
        jsonc
    } else {
        config.join("opencode.json")
    }
}

/// Where a config keeps its MCP servers: in `mcp.servers`, or in `mcp` itself
/// as OpenCode 1 did, which 2 still reads. A server called `servers` has a type.
fn servers_path(config: &Value) -> &'static [&'static str] {
    match config["mcp"].get("servers") {
        Some(servers) if servers.is_object() && !servers["type"].is_string() => &["mcp", "servers"],
        _ => &["mcp"],
    }
}

/// `config`'s MCP servers by name, where [`servers_path`] says they are.
fn servers_of(config: &Value) -> &Value {
    servers_path(config)
        .iter()
        .fold(config, |value, key| &value[key])
}

/// The servers of OpenCode's `mcp`: `remote` ones with a URL, `local` ones
/// with a command (a wrapper of a URL is that URL).
fn servers(config: &Value) -> Vec<vendetta_harness::wire::ImportServer> {
    let Some(mcp) = servers_of(config).as_object() else {
        return Vec::new();
    };
    let mut list: Vec<_> = mcp
        .iter()
        .map(
            |(name, entry)| match (entry["type"].as_str(), entry["url"].as_str()) {
                (Some("remote"), Some(url)) => {
                    let headers = entry["headers"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                        .collect();
                    tools_import::http_server(name, url, headers)
                }
                _ => {
                    let command: Vec<String> = entry["command"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|word| word.as_str().map(str::to_owned))
                        .collect();
                    match command
                        .split_first()
                        .and_then(|(program, args)| tools_import::mcp_remote(program, args))
                    {
                        Some((url, headers)) => tools_import::http_server(name, &url, headers),
                        None => tools_import::stdio_server(name),
                    }
                }
            },
        )
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

pub(crate) fn import(config: &Path, request: &ImportRequest) -> Result<Imported> {
    let skills = config.join("skills");
    let file = config_file(config);
    let text = read(&file)?;
    let held = config_edit::parse(text.as_deref().unwrap_or_default())
        .with_context(|| format!("{} is not JSON", file.display()))?;
    match request {
        ImportRequest::List => Ok(Imported::List(ImportList {
            harness: "opencode".into(),
            skills: tools_import::skills_in(&skills, |_, _| false),
            servers: servers(&held)
                .into_iter()
                .filter(|server| server.name != "vendetta")
                .collect(),
        })),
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
                tools_import::remove_listed(&skills, name, listed)?.record(name, &mut done);
            }
            let mut edited = text.clone();
            for name in servers {
                if name == "vendetta" {
                    done.skipped.push(skip(name, "Vendetta's own"));
                } else if servers_of(&held).get(name).is_none() {
                    done.skipped.push(skip(name, "not found"));
                } else {
                    edited = Some(config_edit::remove(
                        edited.as_deref().unwrap_or_default(),
                        &[servers_path(&held), &[name.as_str()]].concat(),
                    )?);
                    done.removed.servers.push(name.clone());
                }
            }
            if edited != text {
                config_edit::write_if_changed(
                    &file,
                    text.as_deref(),
                    edited.as_deref().unwrap_or_default(),
                    vendetta_harness::config_edit::Whose::Owner,
                )?;
            }
            Ok(Imported::Done(done))
        }
    }
}
