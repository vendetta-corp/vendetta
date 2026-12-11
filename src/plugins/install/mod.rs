//! Plugins installed from a Git repository (docs/plugins.md, "Installing
//! one"): fetched into Vendetta's data folder, read from their
//! `vendetta-plugin.toml`, shown to the owner with what they ask for, built
//! or downloaded once the owner confirms, and given a `[plugins.NAME]` that
//! is off until the owner turns it on. Each keeps a record of its source and
//! commit; an update is fetched and confirmed the same way, never on its own.
//!
//! `cli` is `vendetta plugin`, `index` the public index, `page` Settings'
//! Plugins in the apps, `auto` installs where the config turns one on. Rules: docs/dev/plugin-install.md.

pub(crate) mod auto;
pub(crate) mod cli;
pub(crate) mod first_party;
pub(crate) mod manifest;
pub(crate) mod page;
use vendetta_base::install::{FETCH_TIME, STAGING, config, fetch, index, root, run, tempfile_in};
use vendetta_base::source;

use anyhow::{Context, Result, bail, ensure};
use manifest::Manifest;
use serde::{Deserialize, Serialize};
use source::Source;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Fetching a repository or a download.
/// A plugin's build.
const BUILD_TIME: Duration = Duration::from_secs(30 * 60);
/// The most a download may be.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const RECORD: &str = "install.json";

/// What `vendetta plugin` keeps of an installed plugin.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Record {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: Source,
    pub commit: String,
    pub installed_ms: i64,
    /// What it asked for, as the owner confirmed it.
    pub asks: Vec<String>,
    /// Its clone, which its command runs from.
    pub checkout: PathBuf,
    /// Its keys a coordinator may share (the manifest's `shared`), which the
    /// worker's shared layer keeps (`vendetta_protocol::shared_keys::Registry`).
    #[serde(default)]
    pub shared: Vec<String>,
}

impl Record {
    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }
}

/// A fetched plugin the owner has not confirmed yet: its clone, its
/// manifest, and its commit.
pub struct Reviewed {
    pub source: Source,
    pub commit: String,
    pub manifest: Manifest,
    staged: fetch::Staged,
}

impl Reviewed {
    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }

    pub fn folder(&self) -> PathBuf {
        self.staged.folder()
    }

    /// What it asks for, each line marked new where `before` lacked it.
    pub fn asks_against(&self, before: Option<&Record>) -> Vec<String> {
        self.manifest
            .asks()
            .into_iter()
            .map(|ask| match before {
                Some(record) if !record.asks.contains(&ask) => format!("New: {ask}"),
                _ => ask,
            })
            .collect()
    }
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// Fetches `source` and reads its manifest, building nothing.
pub fn review(source: &Source, quiet: bool) -> Result<Reviewed> {
    review_at(source, None, quiet)
}

/// As [`review`], at `commit` when given.
pub fn review_at(source: &Source, commit: Option<&str>, quiet: bool) -> Result<Reviewed> {
    let staged = fetch::stage_at(source, commit, &root().join(STAGING), quiet)?;
    let mut reviewed = Reviewed {
        source: source.clone(),
        commit: staged.commit.clone(),
        manifest: Manifest::default(),
        staged,
    };
    let folder = reviewed.folder();
    reviewed.manifest = Manifest::read(&folder)?;
    ensure!(
        reviewed.manifest.download_here().is_some()
            || reviewed.manifest.download.is_empty()
            || reviewed.manifest.build_command().is_some(),
        "{} has no download for {} and no build",
        reviewed.manifest.name,
        manifest::platform()
    );
    Ok(reviewed)
}

/// The record of installed plugin `name`.
pub fn record(name: &str) -> Result<Option<Record>> {
    let path = root().join(name).join(RECORD);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| path.display().to_string())?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Every installed plugin, by name.
pub fn list() -> Vec<Record> {
    let Ok(entries) = std::fs::read_dir(root()) else {
        return Vec::new();
    };
    let mut records: Vec<Record> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            vendetta_plugins::valid_name(&name)
                .then(|| record(&name).ok().flatten())
                .flatten()
        })
        .collect();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    records
}

/// Builds or downloads `reviewed` in its clone.
fn prepare(reviewed: &Reviewed, quiet: bool) -> Result<()> {
    let folder = reviewed.folder();
    if let Some(download) = reviewed.manifest.download_here() {
        let target = folder.join(download.path.trim_start_matches("./"));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let partial = tempfile_in(&root().join(STAGING), "download")?;
        let argv: Vec<String> = [
            "curl",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            &MAX_DOWNLOAD.to_string(),
            "--output",
            &partial.to_string_lossy(),
            "--",
            &download.url,
        ]
        .map(str::to_owned)
        .into();
        let fetched = run(&argv, None, FETCH_TIME, quiet).and_then(|()| {
            let bytes = std::fs::read(&partial)?;
            manifest::check_digest(&bytes, &download.sha256)
        });
        if let Err(error) = fetched {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
        std::fs::rename(&partial, &target)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    } else if let Some(build) = reviewed.manifest.build_command() {
        run(build, Some(&folder), BUILD_TIME, quiet)?;
    }
    // A program its command names in its folder must be there now.
    for arg in &reviewed.manifest.command {
        if let Some(path) = arg.strip_prefix("./") {
            ensure!(
                folder.join(path).exists(),
                "{arg} is missing after its build"
            );
        }
    }
    Ok(())
}

/// Installs `reviewed`, which the owner confirmed: built or downloaded, moved
/// into its folder, its table written to the config at `config_path` (off,
/// or the owner's settings kept on an update), and its record kept.
pub fn install(reviewed: Reviewed, config_path: &Path, quiet: bool) -> Result<Record> {
    let name = reviewed.manifest.name.clone();
    let before = record(&name)?;
    let existing = config::table(config_path, &name)?;
    // A table that runs a program of its own is not this install's, even
    // where one was installed before; one that only turns it on or sets its
    // settings waits for it.
    if existing
        .as_ref()
        .is_some_and(|table| owners_command(&name, table))
    {
        bail!(
            "Your config's [plugins.{name}] runs a program of your own: remove its command, or pick another plugin"
        );
    }
    let on_already = before.is_none() && turned_on(&name, config_path);
    if let Some(before) = &before
        && before.source.url != reviewed.source.url
    {
        bail!(
            "{name} is installed from {}: remove it first to install it from {}",
            before.source.text,
            reviewed.source.text
        );
    }
    prepare(&reviewed, quiet)?;
    let folder_root = root().join(&name);
    std::fs::create_dir_all(&folder_root)?;
    let checkout = folder_root.join(reviewed.short_commit());
    if checkout.exists() {
        std::fs::remove_dir_all(&checkout)?;
    }
    std::fs::rename(&reviewed.staged.dir, &checkout)?;
    let folder = reviewed.source.folder(&checkout);
    let mut table = reviewed.manifest.table(&folder)?;
    // Installed because its config turns it on (here or for every worker):
    // it stays on, and a shared value stays shared.
    if on_already {
        table.remove("enabled");
    }
    // An update keeps what the owner set: on or off, and its settings.
    if let Some(existing) = &existing {
        for (key, value) in existing {
            if !manifest::manifest_key(key) {
                table.insert(key.clone(), value.clone());
            }
        }
    }
    let record = Record {
        name: name.clone(),
        version: reviewed.manifest.version.clone(),
        description: reviewed.manifest.description.clone(),
        source: reviewed.source.clone(),
        commit: reviewed.commit.clone(),
        installed_ms: now_ms(),
        asks: reviewed.manifest.asks(),
        checkout: checkout.clone(),
        shared: reviewed.manifest.shared.clone(),
    };
    let written = config::edit(config_path, |text| config::set_text(text, &name, &table));
    if let Err(error) = written {
        if before
            .as_ref()
            .is_none_or(|before| before.checkout != checkout)
        {
            let _ = std::fs::remove_dir_all(&checkout);
        }
        return Err(error);
    }
    write_record(&record)?;
    // The previous version's folder, once the config runs this one.
    if let Some(before) = before
        && before.checkout != checkout
    {
        let _ = std::fs::remove_dir_all(&before.checkout);
    }
    Ok(record)
}

fn write_record(record: &Record) -> Result<()> {
    let path = root().join(&record.name).join(RECORD);
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(record)?)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// Removes plugin `name`: its table, then its folder.
pub fn remove(name: &str, config_path: &Path) -> Result<()> {
    let record = record(name)?
        .with_context(|| format!("{name} was not installed with `vendetta plugin install`"))?;
    if config::table(config_path, name)?.is_some() {
        config::edit(config_path, |text| config::remove_text(text, name))?;
    }
    std::fs::remove_dir_all(root().join(&record.name))?;
    Ok(())
}

/// Turns installed plugin `name` on or off.
pub fn enable(name: &str, on: bool, config_path: &Path) -> Result<()> {
    ensure!(
        record(name)?.is_some(),
        "{name} was not installed with `vendetta plugin install`"
    );
    config::edit(config_path, |text| config::enable_text(text, name, on))
}

/// Whether plugin `name` is on, the shared layer counted.
pub fn enabled(name: &str, config_path: &Path) -> bool {
    vendetta_base::settings::shared::Layers::read(config_path)
        .ok()
        .map(|layers| layers.effective())
        .and_then(|table| table.get("plugins")?.get(name)?.as_table().cloned())
        .is_some_and(|table| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
}

/// Whether `table`, plugin `name`'s, runs a program of the owner's own: its
/// `command` names nothing in the plugin's install folder.
pub fn owners_command(name: &str, table: &toml::Table) -> bool {
    let folder = root().join(name);
    let names_install = |arg: &toml::Value| {
        arg.as_str()
            .is_some_and(|arg| Path::new(arg).starts_with(&folder))
    };
    match table.get("command") {
        None => false,
        Some(toml::Value::Array(args)) => !args.iter().any(names_install),
        Some(command) => !names_install(command),
    }
}

/// Whether the config sets plugin `name`'s `enabled = true`, its own or shared:
/// what has it installed where it is enabled (`auto`).
pub fn turned_on(name: &str, config_path: &Path) -> bool {
    vendetta_base::settings::shared::Layers::read(config_path)
        .ok()
        .map(|layers| layers.effective())
        .and_then(|table| table.get("plugins")?.get(name)?.get("enabled")?.as_bool())
        == Some(true)
}

/// Removes clones and downloads a run that ended left behind.
pub fn sweep_staging() {
    fetch::sweep(&root().join(STAGING));
}
