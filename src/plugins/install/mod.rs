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
pub(crate) mod fleet;
pub(crate) mod manifest;
use vendetta_base::install::{FETCH_TIME, STAGING, config, fetch, index, root, run, tempfile_in};
use vendetta_base::source;

use anyhow::{Context, Result, bail, ensure};
use manifest::Manifest;
use serde::{Deserialize, Serialize};
use source::Source;
use std::{
    collections::BTreeMap,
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
    let mut kept = serde_json::to_value(record)?;
    kept["source"]["text"] = record.source.given().into();
    std::fs::write(&temporary, serde_json::to_vec_pretty(&kept)?)?;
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

/// What every plugin was given with, for [`Source::signed_in`]. By this
/// worker's own config: a shared source never has a login, so it says nothing
/// of a record's.
pub fn sources(config_path: &Path) -> Vec<(Source, i64)> {
    let layers = vendetta_base::settings::shared::Layers::read(config_path).unwrap_or_default();
    let plugins = layers.own.get("plugins").and_then(toml::Value::as_table);
    let mut configured: BTreeMap<&str, Source> = plugins
        .into_iter()
        .flatten()
        .filter_map(|(name, table)| {
            let source = Source::parse(table.get("source")?.as_str()?, None).ok()?;
            Some((name.as_str(), source))
        })
        .collect();
    let mut known = Vec::new();
    for record in list() {
        let installed = Some((record.source, record.installed_ms));
        known.extend(Source::known(
            configured.remove(record.name.as_str()),
            installed,
        ));
    }
    known.extend(configured.into_values().map(|source| (source, 0)));
    known
}

/// Removes clones and downloads a run that ended left behind.
pub fn sweep_staging() {
    fetch::sweep(&root().join(STAGING));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) const WRITTEN: &str = "https://me:invented-pw@git.example.test/o/notes.git";
    pub(crate) const SHOWN: &str = "https://git.example.test/o/notes.git";
    pub(crate) const RENEWED: &str = "https://me:renewed-pw@git.example.test/o/notes.git";
    pub(crate) const ELSEWHERE: &str = "https://me:invented-pw@git.example.test/o/other.git";

    /// Runs `check` where git finds the plugin `notes`, and `a` and `b` in their
    /// own folders, at the URLs above alone, their user info too, and nothing is
    /// installed; it gets a config's path.
    pub(crate) fn with_notes(check: impl FnOnce(&Path)) {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        for (name, folder) in [("notes", ""), ("a", "a"), ("b", "b")] {
            let folder = repo.join(folder);
            std::fs::create_dir(&folder).unwrap();
            let manifest = format!(
                "name = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"Notes\"\ncommand = [\"./run\"]\n"
            );
            std::fs::write(folder.join(manifest::FILE), manifest).unwrap();
            std::fs::write(folder.join("run"), "").unwrap();
        }
        let config = temp.path().join("config.toml");
        git(&config, &["init", "-q", "-b", "main"]);
        git(&config, &["add", "."]);
        commit(&config, "first");
        let gitconfig = temp.path().join("gitconfig");
        std::fs::write(
            &gitconfig,
            format!(
                "[url \"file://{}\"]\n\tinsteadOf = {WRITTEN}\n\tinsteadOf = {RENEWED}\n\tinsteadOf = {ELSEWHERE}\n",
                repo.display()
            ),
        )
        .unwrap();
        let instance = vendetta_instance::Instance::new("plugin-source");
        instance.set_var("XDG_DATA_HOME", temp.path().join("data"));
        instance.set_var("GIT_CONFIG_GLOBAL", &gitconfig);
        instance.run(|| check(&config));
    }

    /// Git in the plugin's repository, beside `config`.
    fn git(config: &Path, args: &[&str]) {
        let mut git = vendetta_instance::command("git");
        git.arg("-C").arg(config.with_file_name("repo"));
        git.args(["-c", "user.name=t", "-c", "user.email=t@t"]);
        assert!(git.args(args).status().unwrap().success(), "{args:?}");
    }

    /// Another commit of the plugin's, for the config [`with_notes`] gave.
    pub(crate) fn commit(config: &Path, message: &str) {
        git(config, &["commit", "-q", "--allow-empty", "-m", message]);
    }

    pub(crate) fn reviewed(url: &str) -> Reviewed {
        review(&Source::parse(url, None).unwrap(), true).unwrap()
    }

    #[test]
    fn an_install_knows_its_repository_whatever_the_user_info_and_names_none() {
        with_notes(|config| {
            install(reviewed(WRITTEN), config, true).unwrap();
            let error = install(reviewed(ELSEWHERE), config, true)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&format!("from {SHOWN}: remove")), "{error}");
            assert!(!error.contains("invented-pw"), "{error}");
            let renewed = install(reviewed(RENEWED), config, true).unwrap();
            assert_eq!(renewed.source.text, SHOWN);
            // Its record, read back, keeps the login.
            assert_eq!(record("notes").unwrap().unwrap(), renewed);
            assert_eq!(renewed.source.given(), RENEWED);
        });
    }
}
