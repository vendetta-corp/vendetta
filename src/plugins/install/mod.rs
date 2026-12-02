//! Plugins installed from a Git repository (docs/plugins.md, "Installing
//! one"): fetched into Vendetta's data folder, read from their
//! `vendetta-plugin.toml`, shown to the owner with what they ask for, built
//! or downloaded once the owner confirms, and given a `[plugins.NAME]` that
//! is off until the owner turns it on. Each keeps a record of its source and
//! commit; an update is fetched and confirmed the same way, never on its own.
//!
//! `cli` is `vendetta plugin`, `index` the public index, `page` Settings'
//! Plugins in the apps. Rules: docs/dev/plugin-install.md.

pub(crate) mod cli;
pub(crate) mod config;
pub(crate) mod index;
pub(crate) mod manifest;
pub(crate) mod page;
pub(crate) mod source;

use anyhow::{Context, Result, bail, ensure};
use manifest::Manifest;
use serde::{Deserialize, Serialize};
use source::Source;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Fetching a repository or a download.
const FETCH_TIME: Duration = Duration::from_secs(5 * 60);
/// A plugin's build.
const BUILD_TIME: Duration = Duration::from_secs(30 * 60);
/// The most a download may be.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const RECORD: &str = "install.json";
const STAGING: &str = ".staging";

/// Installed plugins' folders: `<data>/plugins/NAME/COMMIT/`.
pub fn root() -> PathBuf {
    vendetta_protocol::data_directory().join("plugins")
}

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
    staged: PathBuf,
}

impl Reviewed {
    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }

    pub fn folder(&self) -> PathBuf {
        self.source.folder(&self.staged)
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

impl Drop for Reviewed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.staged);
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// Runs `argv` in `cwd` for at most `limit`: its output to stderr, or kept
/// and shown only if it fails when `quiet`.
fn run(argv: &[String], cwd: Option<&Path>, limit: Duration, quiet: bool) -> Result<()> {
    let (program, args) = argv.split_first().context("An empty command")?;
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let log = if quiet {
        let log = tempfile_in(&root().join(STAGING), "log")?;
        let file = std::fs::File::create(&log)?;
        command.stdout(file.try_clone()?).stderr(file);
        Some(log)
    } else {
        command.stdout(std::io::stderr());
        None
    };
    let shown = manifest::shell_words(argv);
    let mut child = command
        .spawn()
        .with_context(|| format!("Running `{shown}`"))?;
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(log) = &log {
                let _ = std::fs::remove_file(log);
            }
            bail!("`{shown}` took over {} minutes", limit.as_secs() / 60);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let output = log
        .as_ref()
        .map(|log| {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            text
        })
        .unwrap_or_default();
    if !status.success() {
        let tail: Vec<&str> = output.lines().rev().take(12).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        bail!("`{shown}` failed ({status}){}", {
            if tail.is_empty() {
                String::new()
            } else {
                format!(":\n{}", tail.join("\n"))
            }
        });
    }
    Ok(())
}

/// A new path in `folder` that nothing holds.
fn tempfile_in(folder: &Path, what: &str) -> Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(folder)?;
    Ok(folder.join(format!(
        "{what}-{}-{}-{}",
        std::process::id(),
        now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Fetches `source` and reads its manifest, building nothing.
pub fn review(source: &Source, quiet: bool) -> Result<Reviewed> {
    let staged = tempfile_in(&root().join(STAGING), "clone")?;
    let mut reviewed = Reviewed {
        source: source.clone(),
        commit: String::new(),
        manifest: Manifest::default(),
        staged,
    };
    reviewed.commit = source.fetch(&reviewed.staged, quiet)?;
    let folder = reviewed.folder();
    ensure!(
        folder.is_dir(),
        "{} has no folder {}",
        source.url,
        source.subdir.as_deref().unwrap_or_default()
    );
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
    if existing.is_some() && before.is_none() {
        bail!("Your config already has [plugins.{name}]: remove it, or pick another plugin");
    }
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
    std::fs::rename(&reviewed.staged, &checkout)?;
    let folder = reviewed.source.folder(&checkout);
    let mut table = reviewed.manifest.table(&folder)?;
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

/// Whether plugin `name`'s table turns it on.
pub fn enabled(name: &str, config_path: &Path) -> bool {
    config::table(config_path, name)
        .ok()
        .flatten()
        .is_some_and(|table| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
}

/// Removes clones and downloads a run that ended left behind.
pub fn sweep_staging() {
    let Ok(entries) = std::fs::read_dir(root().join(STAGING)) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(24 * 3600));
        if old {
            let path = entry.path();
            let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
        }
    }
}
