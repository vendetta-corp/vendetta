//! Sources and what they hold: the shipped official index, the owner's own
//! apps, and added sources' indexes (fetched, cached); an added source's
//! apps run at its current version, or, for a source the owner reviews, at the
//! version the owner allowed, pinned to its hashes; and each app's files,
//! fetched by hash, read and checked against its hashes.

use crate::fetch::{self, Fetch};
use crate::manifest::{self, App, Folder, Index, sha256_hex};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const OFFICIAL: &str = "vendetta";
pub const LOCAL: &str = "local";

/// Where everything is.
#[derive(Clone)]
pub struct Paths {
    /// `<state>/plugins/apps`.
    pub state: PathBuf,
    /// `<data>/vendetta/marketplace`: `vendetta/` the shipped apps.
    pub market: PathBuf,
    /// The owner's own apps: `<data>/vendetta/marketplace/local`, or, for a
    /// person's worker, `<state>/plugins/apps/local`, never the admin's.
    pub local: PathBuf,
    /// The pages folder.
    pub pages: PathBuf,
}

impl Paths {
    /// `person`: this worker is a person's under the admin's account, whose
    /// data folder is the admin's.
    pub fn from_env(person: bool) -> Self {
        let state = vendetta_protocol::state_directory();
        let apps = state.join("plugins/apps");
        // An owned test's own marketplace: its data folder is also where
        // rootless Podman keeps containers, so a test never moves it.
        let market = std::env::var_os("VENDETTA_TEST_MARKETPLACE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_directory().join("marketplace"));
        Self {
            local: if person {
                apps.join(LOCAL)
            } else {
                market.join(LOCAL)
            },
            market,
            pages: state.join("pages"),
            state: apps,
        }
    }
}

/// `$XDG_DATA_HOME/vendetta`, else `~/.local/share/vendetta`.
pub fn data_directory() -> PathBuf {
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(data).join("vendetta");
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/vendetta")
}

/// A source the owner added, or the config names.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Added {
    pub name: String,
    pub url: String,
    /// Each app waits for the owner's Allow before agents use it.
    #[serde(default)]
    pub review: bool,
}

/// A source's name: a lowercase letter, then `[a-z0-9-]`, at most 19, so
/// `app-SOURCE_ID` stays a page id; never `vendetta` or `local`.
pub fn valid_source(name: &str) -> bool {
    (1..=19).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && manifest::valid_id(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Official,
    Local,
    Added,
}

/// One source as last read.
pub struct Catalog {
    pub name: String,
    pub trust: Trust,
    pub url: Option<String>,
    /// From the config: removed and changed there, not with `source`.
    pub configured: bool,
    /// An added source whose apps each wait for the owner's Allow.
    pub review: bool,
    pub index: Option<Index>,
    pub fetched_ms: Option<i64>,
    pub error: Option<String>,
}

impl Catalog {
    pub fn app(&self, id: &str) -> Option<&App> {
        self.index.as_ref()?.apps.iter().find(|app| app.id == id)
    }
}

/// An app the owner allowed from a source they review: its entry as they saw it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Allowed {
    pub app: App,
    pub allowed_ms: i64,
}

/// Who added one of the owner's own apps.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Adder {
    /// The owner, from their own shell or the apps.
    Owner,
    /// An agent, by its chat's conversation key.
    Chat(String),
}

/// An app in the owner's own: who added it, and when.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Local {
    pub by: Adder,
    pub added_ms: i64,
}

#[derive(Default, Deserialize, Serialize)]
struct Cached {
    fetched_ms: i64,
    index: Option<Index>,
}

/// An app's files, checked: what assembling and `use` read.
pub struct Files {
    pub app: App,
    pub bytes: HashMap<String, Vec<u8>>,
}

impl Files {
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.bytes.get(path).map(Vec::as_slice)
    }

    pub fn text(&self, path: Option<&str>) -> Option<String> {
        path.and_then(|p| self.get(p))
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// What an app is, for telling versions apart and pinning an Allow: the
/// whole entry, manifest and files with their hashes and URLs, as canonical
/// JSON (the entry's fields in their fixed order).
pub fn digest(app: &App) -> String {
    sha256_hex(&serde_json::to_vec(app).expect("an app serializes"))
}

pub struct Store {
    pub paths: Paths,
    fetch: Box<dyn Fetch>,
    configured: Vec<Added>,
    added: Vec<Added>,
    pub catalogs: BTreeMap<String, Catalog>,
    /// What the owner allowed from sources they review, by `SOURCE/ID`.
    pub allowed: BTreeMap<String, Allowed>,
    /// The owner's own apps' records, by id.
    pub locals: BTreeMap<String, Local>,
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, 0o644)
}

fn write_atomic_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let dir = path.parent().context("No folder")?;
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let written = (|| -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        // A leftover from a crash is replaced, never written through.
        let _ = std::fs::remove_file(&temporary);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)?;
        file.write_all(bytes)?;
        // On disk before it replaces the old: a crash leaves one or the other whole.
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// [`write_file`], readable by this user alone.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, 0o600)
}

pub fn save_json(path: &Path, value: &impl Serialize) -> Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic(path, bytes)
}

/// The plugin's own state file; one that does not read (cut short, or of
/// another shape) is kept aside as `NAME.broken-MS` and the plugin starts
/// without it, saying so, rather than failing at every start.
pub fn load_json<T: for<'a> Deserialize<'a> + Default>(path: &Path) -> Result<T> {
    let failed = match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => return Ok(value),
            Err(error) => anyhow::Error::from(error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => anyhow::Error::from(error),
    };
    let aside = path.with_file_name(format!(
        "{}.broken-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        now_ms()
    ));
    std::fs::rename(path, &aside).with_context(|| {
        format!(
            "{} does not read ({failed:#}), nor moves aside",
            path.display()
        )
    })?;
    eprintln!(
        "vendetta-apps: {} did not read ({failed:#}); kept as {} and started without it",
        path.display(),
        aside.display()
    );
    Ok(T::default())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// `SOURCE/ID` read.
pub fn split(full: &str) -> Result<(&str, &str)> {
    let (source, id) = full
        .split_once('/')
        .with_context(|| format!("Name the app as SOURCE/ID, such as vendetta/{full}"))?;
    ensure!(
        manifest::valid_id(id) && (source == OFFICIAL || source == LOCAL || valid_source(source)),
        "No app {full}"
    );
    Ok((source, id))
}

impl Store {
    pub fn open(paths: Paths, configured: Vec<Added>, fetch: Box<dyn Fetch>) -> Result<Self> {
        for added in &configured {
            ensure!(
                valid_source(&added.name) && added.name != OFFICIAL && added.name != LOCAL,
                "[plugins.apps] sources: {:?} is 1 to 19 of a-z, 0-9, and -, not vendetta or local",
                added.name
            );
            fetch::check_url(&added.url)?;
        }
        let added: Vec<Added> = load_json(&paths.state.join("sources.json"))?;
        let allowed: BTreeMap<String, Allowed> = load_json(&paths.state.join("allowed.json"))?;
        let locals = load_json(&paths.state.join("local.json"))?;
        let mut store = Self {
            locals,
            paths,
            fetch,
            configured,
            added,
            catalogs: BTreeMap::new(),
            allowed,
        };
        store.read_all();
        Ok(store)
    }

    /// Every source in the order pages list them: the owner's own, official, added.
    pub fn sources(&self) -> Vec<&Catalog> {
        let mut list: Vec<&Catalog> = self.catalogs.values().collect();
        list.sort_by_key(|c| {
            (
                c.trust != Trust::Local,
                c.trust != Trust::Official,
                c.name.clone(),
            )
        });
        list
    }

    /// Puts a checked app into the owner's own, recording `by` as who added
    /// it; one there already is replaced only by a higher version. Whether
    /// it replaced one.
    pub fn add_local(&mut self, folder: &Folder, by: Adder) -> Result<bool> {
        let id = folder.app.id.clone();
        let target = self.paths.local.join(&id);
        let old = Folder::read(&target).ok();
        if let Some(old) = &old {
            ensure!(
                manifest::version_order(&folder.app.version, &old.app.version).is_gt(),
                "local/{id} is version {} already; raise app.json's version above it to update it",
                old.app.version
            );
        }
        crate::scaffold::copy(folder, &target)?;
        self.locals.insert(
            id,
            Local {
                by,
                added_ms: now_ms(),
            },
        );
        save_json(&self.paths.state.join("local.json"), &self.locals)?;
        self.read_all();
        Ok(old.is_some())
    }

    /// Removes one of the owner's own apps; pages in use keep their files.
    pub fn remove_local(&mut self, id: &str) -> Result<()> {
        ensure!(manifest::valid_id(id), "No app local/{id}");
        let target = self.paths.local.join(id);
        ensure!(target.join("app.json").is_file(), "No app local/{id}");
        std::fs::remove_dir_all(&target)?;
        self.locals.remove(id);
        save_json(&self.paths.state.join("local.json"), &self.locals)?;
        self.read_all();
        Ok(())
    }

    fn added_list(&self) -> Vec<(Added, bool)> {
        let mut list: Vec<(Added, bool)> =
            self.configured.iter().cloned().map(|a| (a, true)).collect();
        for added in &self.added {
            if !list.iter().any(|(a, _)| a.name == added.name) {
                list.push((added.clone(), false));
            }
        }
        list
    }

    /// Reads the shipped and local sources again, and added ones from their cache.
    pub fn read_all(&mut self) {
        let mut catalogs = BTreeMap::new();
        let official = self.paths.market.join(OFFICIAL).join("index.json");
        let (index, error) = match std::fs::read(&official) {
            Ok(bytes) => match Index::parse(&bytes) {
                Ok(index) => (Some(index), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            },
            Err(_) => (None, Some("Not installed: run install.sh".into())),
        };
        catalogs.insert(
            OFFICIAL.to_owned(),
            Catalog {
                name: OFFICIAL.into(),
                trust: Trust::Official,
                url: None,
                configured: true,
                review: false,
                index,
                fetched_ms: None,
                error,
            },
        );
        let local = self.paths.local.clone();
        // A folder that does not read is named, and hides no other app.
        let (index, error) = match manifest::read_folders_each(&local) {
            Ok((folders, problems)) => (
                Some(Index {
                    vendetta_apps: manifest::FORMAT,
                    name: "Your apps".into(),
                    apps: folders.into_iter().map(|f| f.app).collect(),
                }),
                (!problems.is_empty()).then(|| problems.join("; ")),
            ),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        catalogs.insert(
            LOCAL.to_owned(),
            Catalog {
                name: LOCAL.into(),
                trust: Trust::Local,
                url: None,
                configured: true,
                review: false,
                index,
                fetched_ms: None,
                error,
            },
        );
        for (added, configured) in self.added_list() {
            let cached: Cached = load_json(&self.cache_path(&added.name)).unwrap_or_default();
            let old = self.catalogs.remove(&added.name);
            catalogs.insert(
                added.name.clone(),
                Catalog {
                    error: old.as_ref().and_then(|c| c.error.clone()),
                    name: added.name,
                    trust: Trust::Added,
                    url: Some(added.url),
                    configured,
                    review: added.review,
                    index: cached.index,
                    fetched_ms: (cached.fetched_ms > 0).then_some(cached.fetched_ms),
                },
            );
        }
        self.catalogs = catalogs;
    }

    fn cache_path(&self, name: &str) -> PathBuf {
        self.paths.state.join("cache").join(format!("{name}.json"))
    }

    /// Fetches an added source's index again.
    pub fn refresh(&mut self, name: &str) -> Result<()> {
        let cache = self.cache_path(name);
        let catalog = self.catalogs.get_mut(name).context("No such source")?;
        let Some(url) = catalog.url.clone() else {
            return Ok(());
        };
        let host = fetch::host(&url).context("A source is an https URL")?;
        let got = self
            .fetch
            .get(
                &url,
                &host,
                manifest::MAX_INDEX,
                Instant::now() + fetch::DEADLINE,
            )
            .and_then(|bytes| Index::parse(&bytes));
        match got {
            Ok(index) => {
                let cached = Cached {
                    fetched_ms: now_ms(),
                    index: Some(index),
                };
                save_json(&cache, &cached)?;
                catalog.index = cached.index;
                catalog.fetched_ms = Some(cached.fetched_ms);
                catalog.error = None;
                Ok(())
            }
            Err(error) => {
                catalog.error = Some(format!("{error:#}"));
                Err(error)
            }
        }
    }

    /// Fetches every added source not read within `age_ms`; errors stay on
    /// their sources.
    pub fn refresh_stale(&mut self, age_ms: i64) {
        let now = now_ms();
        let stale: Vec<String> = self
            .catalogs
            .values()
            .filter(|c| c.trust == Trust::Added && c.fetched_ms.is_none_or(|t| now - t >= age_ms))
            .map(|c| c.name.clone())
            .collect();
        for name in stale {
            if let Err(error) = self.refresh(&name) {
                eprintln!("vendetta-apps: source {name}: {error:#}");
            }
        }
    }

    pub fn add_source(&mut self, name: &str, url: &str, review: bool) -> Result<()> {
        ensure!(
            valid_source(name) && name != OFFICIAL && name != LOCAL,
            "A source's name is 1 to 19 of a-z, 0-9, and -, starting with a letter; not vendetta or local"
        );
        fetch::check_url(url)?;
        ensure!(
            !self.catalogs.contains_key(name),
            "There is a source {name} already"
        );
        self.added.push(Added {
            name: name.into(),
            url: url.into(),
            review,
        });
        save_json(&self.paths.state.join("sources.json"), &self.added)?;
        self.read_all();
        self.refresh(name)
            .with_context(|| format!("Added {name}, but its index did not read"))
    }

    pub fn remove_source(&mut self, name: &str) -> Result<()> {
        let catalog = self
            .catalogs
            .get(name)
            .with_context(|| format!("No source {name}"))?;
        ensure!(catalog.trust == Trust::Added, "{name} ships with Vendetta");
        ensure!(
            !catalog.configured,
            "{name} is in the config's [plugins.apps] sources: remove it there"
        );
        self.added.retain(|a| a.name != name);
        save_json(&self.paths.state.join("sources.json"), &self.added)?;
        let _ = std::fs::remove_file(self.cache_path(name));
        self.forget_allowed(name)?;
        self.read_all();
        Ok(())
    }

    /// Turns a source's review on or off. Off, its apps run at their current
    /// version and what was allowed is forgotten; on, each app in use
    /// (`in_use`, as `SOURCE/ID`) stays allowed at the version listed now, and
    /// the rest wait for the owner's Allow.
    pub fn set_review(&mut self, name: &str, review: bool, in_use: &[String]) -> Result<()> {
        let catalog = self
            .catalogs
            .get(name)
            .with_context(|| format!("No source {name}"))?;
        ensure!(
            catalog.trust == Trust::Added,
            "{name} ships with Vendetta: it is never reviewed"
        );
        ensure!(
            !catalog.configured,
            "{name} is in the config's [plugins.apps] sources: set its review there"
        );
        let added = self
            .added
            .iter_mut()
            .find(|a| a.name == name)
            .with_context(|| format!("No source {name}"))?;
        if added.review == review {
            return Ok(());
        }
        added.review = review;
        save_json(&self.paths.state.join("sources.json"), &self.added)?;
        self.forget_allowed(name)?;
        self.read_all();
        if review {
            let prefix = format!("{name}/");
            for full in in_use.iter().filter(|f| f.starts_with(&prefix)) {
                let Ok((_, app)) = self.listed(full) else {
                    continue;
                };
                let app = app.clone();
                // Fetched now while the source serves it; `use` fetches again what is missing.
                if let Err(error) = self.fetch_app(full, &app) {
                    eprintln!("vendetta-apps: {full}: {error:#}");
                }
                self.allowed.insert(
                    full.clone(),
                    Allowed {
                        app,
                        allowed_ms: now_ms(),
                    },
                );
            }
            self.save_allowed()?;
        }
        Ok(())
    }

    fn forget_allowed(&mut self, name: &str) -> Result<()> {
        let prefix = format!("{name}/");
        self.allowed.retain(|key, _| !key.starts_with(&prefix));
        self.save_allowed()
    }

    fn save_allowed(&self) -> Result<()> {
        save_json(&self.paths.state.join("allowed.json"), &self.allowed)
    }

    fn blob(&self, sha: &str) -> PathBuf {
        self.paths.state.join("blobs").join(sha)
    }

    /// The app as its source lists it now.
    pub fn listed(&self, full: &str) -> Result<(&Catalog, &App)> {
        let (source, id) = split(full)?;
        let catalog = self
            .catalogs
            .get(source)
            .with_context(|| format!("No source {source}"))?;
        let app = catalog.app(id).with_context(|| format!("No app {full}"))?;
        Ok((catalog, app))
    }

    /// The version of the app that runs: official, local, and an added
    /// source's apps as listed now; a reviewed source's as the owner allowed
    /// it. `Err` says what to tell the owner.
    pub fn runnable(&self, full: &str) -> Result<App> {
        let (source, id) = split(full)?;
        let catalog = self
            .catalogs
            .get(source)
            .with_context(|| format!("No source {source}"))?;
        if !catalog.review {
            return catalog
                .app(id)
                .cloned()
                .with_context(|| format!("No app {full}"));
        }
        ensure!(catalog.app(id).is_some(), "No app {full}");
        match self.allowed.get(full) {
            Some(allowed) => Ok(allowed.app.clone()),
            None => bail!(
                "{full} is from the source {source}, whose apps the owner reviews one by one: \
                 agents use it once the owner allows it. Ask the owner to open Apps, find {full} \
                 in the Marketplace, and press Allow."
            ),
        }
    }

    /// Whether a reviewed source's app waits for the owner's first Allow.
    pub fn waits(&self, full: &str) -> bool {
        self.listed(full).is_ok_and(|(c, _)| c.review) && !self.allowed.contains_key(full)
    }

    /// Whether a reviewed source lists a version other than the one allowed.
    pub fn update_waits(&self, full: &str) -> bool {
        match (self.allowed.get(full), self.listed(full)) {
            (Some(allowed), Ok((catalog, listed))) => {
                catalog.review && digest(&allowed.app) != digest(listed)
            }
            _ => false,
        }
    }

    /// The runnable version's files, each checked against its hash.
    pub fn files(&self, full: &str) -> Result<Files> {
        let (source, id) = split(full)?;
        let app = self.runnable(full)?;
        let mut bytes = HashMap::new();
        match self.catalogs[source].trust {
            Trust::Local => {
                let folder = Folder::read(&self.paths.local.join(id))?;
                for (file, data) in folder.app.files.iter().zip(folder.bytes) {
                    bytes.insert(file.path.clone(), data);
                }
                return Ok(Files {
                    app: folder.app,
                    bytes,
                });
            }
            Trust::Official => {
                for file in &app.files {
                    let path = self.paths.market.join(OFFICIAL).join(id).join(&file.path);
                    let data = std::fs::read(&path)
                        .with_context(|| format!("Cannot read {}", path.display()))?;
                    check(&file.path, &data, &file.sha256)?;
                    bytes.insert(file.path.clone(), data);
                }
            }
            Trust::Added => {
                for file in &app.files {
                    let data = std::fs::read(self.blob(&file.sha256))
                        .with_context(|| format!("{full}'s {} is not fetched", file.path))?;
                    check(&file.path, &data, &file.sha256)?;
                    bytes.insert(file.path.clone(), data);
                }
            }
        }
        Ok(Files { app, bytes })
    }

    /// The owner allows a reviewed source's app, as listed now, which must be
    /// what they saw: `seen` is its digest when they pressed Allow.
    pub fn allow(&mut self, full: &str, seen: &str) -> Result<App> {
        let (catalog, app) = self.listed(full)?;
        ensure!(
            catalog.review,
            "{full} needs no Allow: its source is not reviewed"
        );
        ensure!(
            digest(app) == seen,
            "{full} changed since this page showed it: look at it again"
        );
        let app = app.clone();
        self.fetch_files(full)?;
        self.allowed.insert(
            full.to_owned(),
            Allowed {
                app: app.clone(),
                allowed_ms: now_ms(),
            },
        );
        self.save_allowed()?;
        Ok(app)
    }
}

impl Store {
    /// An added source's app's files as listed now, fetched into the blob store by hash
    /// (each checked; within the fetch limits and deadline), allowing nothing.
    pub fn fetch_files(&self, full: &str) -> Result<()> {
        let (_, app) = self.listed(full)?;
        self.fetch_app(full, &app.clone())
    }

    /// The files of the version that runs, fetched when missing: what `use`
    /// reads. Nothing to fetch for an official or local app.
    pub fn fetch_runnable(&self, full: &str) -> Result<()> {
        let (source, _) = split(full)?;
        if self.catalogs.get(source).map(|c| c.trust) != Some(Trust::Added) {
            return Ok(());
        }
        self.fetch_app(full, &self.runnable(full)?)
    }

    /// Whether every file of the version that runs is in the blob store.
    pub fn fetched(&self, full: &str) -> bool {
        self.runnable(full)
            .is_ok_and(|app| app.files.iter().all(|f| self.blob(&f.sha256).is_file()))
    }

    fn fetch_app(&self, full: &str, app: &App) -> Result<()> {
        let (source, _) = split(full)?;
        let catalog = self
            .catalogs
            .get(source)
            .with_context(|| format!("No source {source}"))?;
        ensure!(catalog.trust == Trust::Added, "{full} needs no fetching");
        let url = catalog.url.clone().context("No URL")?;
        let deadline = Instant::now() + fetch::DEADLINE;
        let mut fetched = Vec::new();
        let mut left = manifest::MAX_FETCHED;
        for file in &app.files {
            if self.blob(&file.sha256).is_file() {
                continue;
            }
            let at = match &file.url {
                Some(at) => at.clone(),
                None => fetch::beside(&url, &format!("{}/{}", app.id, file.path)),
            };
            let file_host = fetch::host(&at).context("A file's url is https")?;
            // Never more than the file's size, nor than the app's total leaves.
            let data = self
                .fetch
                .get(&at, &file_host, file.size.min(left), deadline)?;
            left = left.saturating_sub(data.len() as u64);
            ensure!(
                data.len() as u64 == file.size,
                "{}'s size is not as listed",
                file.path
            );
            check(&file.path, &data, &file.sha256)?;
            fetched.push((file.sha256.clone(), data));
        }
        for (sha, data) in fetched {
            write_atomic(&self.blob(&sha), &data)?;
        }
        Ok(())
    }

    /// The listed version's files of an app that does not run yet (a reviewed source's,
    /// waiting for the owner), from the blob store, each checked: what its preview draws.
    pub fn listed_files(&self, full: &str) -> Result<Files> {
        let (_, app) = self.listed(full)?;
        let mut bytes = HashMap::new();
        for file in &app.files {
            let data = std::fs::read(self.blob(&file.sha256))
                .with_context(|| format!("{full}'s {} is not fetched", file.path))?;
            check(&file.path, &data, &file.sha256)?;
            bytes.insert(file.path.clone(), data);
        }
        Ok(Files {
            app: app.clone(),
            bytes,
        })
    }
}

fn check(path: &str, data: &[u8], sha: &str) -> Result<()> {
    ensure!(
        sha256_hex(data) == sha,
        "{path} is not the file its source lists: its hash differs"
    );
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Answers from a map of URLs, counting what it was asked.
    #[derive(Clone, Default)]
    pub struct Fake(
        pub Rc<RefCell<HashMap<String, Vec<u8>>>>,
        pub Rc<RefCell<Vec<String>>>,
    );

    impl Fetch for Fake {
        fn get(&self, url: &str, _: &str, limit: u64, _: Instant) -> Result<Vec<u8>> {
            self.1.borrow_mut().push(url.into());
            let data = self.0.borrow().get(url).cloned().context("404")?;
            ensure!(data.len() as u64 <= limit, "too large");
            Ok(data)
        }
    }

    pub fn fixture_app(dir: &Path, id: &str, html: &str) {
        let app = dir.join(id);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("app.json"),
            format!(
                r#"{{"id":"{id}","name":"Fixture {id}","version":"1.0.0","summary":"A fixture app.","icon":"list","tags":["test"],"entry":"index.html","agent":"AGENT.md","state":"state.json"}}"#
            ),
        )
        .unwrap();
        std::fs::write(app.join("index.html"), html).unwrap();
        std::fs::write(app.join("AGENT.md"), format!("Notes for {id}.")).unwrap();
        std::fs::write(app.join("state.json"), "{\"version\":1}").unwrap();
    }

    pub const PAGE: &str = "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width\">\
        <title>Fixture</title><link rel=\"stylesheet\" href=\"style.css\"></head><body><p>Hi</p>\
        <script src=\"app.js\"></script></body></html>";

    pub fn with_assets(dir: &Path, id: &str) {
        fixture_app(dir, id, PAGE);
        std::fs::write(
            dir.join(id).join("style.css"),
            ":root{--bg:#fff}@media (prefers-color-scheme: dark){:root{--bg:#000}}",
        )
        .unwrap();
        std::fs::write(dir.join(id).join("app.js"), "window.x = 1;").unwrap();
    }

    pub fn store(root: &Path, fake: Fake) -> Store {
        let paths = Paths {
            state: root.join("state"),
            market: root.join("market"),
            local: root.join("market/local"),
            pages: root.join("pages"),
        };
        std::fs::create_dir_all(&paths.pages).unwrap();
        Store::open(paths, Vec::new(), Box::new(fake)).unwrap()
    }

    /// An official source of one app, and an added one served by `fake`.
    pub fn sources(root: &Path, fake: &Fake) -> Store {
        let official = root.join("market/vendetta");
        with_assets(&official, "gym");
        let index = manifest::index_of(&official, Some("Vendetta")).unwrap();
        std::fs::write(
            official.join("index.json"),
            manifest::to_text(&index).unwrap(),
        )
        .unwrap();
        let remote = root.join("remote");
        with_assets(&remote, "timer");
        let index = manifest::index_of(&remote, Some("Ana")).unwrap();
        let mut served = fake.0.borrow_mut();
        served.insert(
            "https://ana.example/apps/index.json".into(),
            manifest::to_text(&index).unwrap().into_bytes(),
        );
        for file in &index.apps[0].files {
            served.insert(
                format!("https://ana.example/apps/timer/{}", file.path),
                std::fs::read(remote.join("timer").join(&file.path)).unwrap(),
            );
        }
        drop(served);
        store(root, fake.clone())
    }

    #[test]
    fn official_and_local_apps_run_and_their_files_are_checked() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        with_assets(&root.path().join("market/local"), "mine");
        store.read_all();
        assert_eq!(
            store
                .sources()
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["local", "vendetta"]
        );
        let files = store.files("vendetta/gym").unwrap();
        assert_eq!(files.get("app.js"), Some(&b"window.x = 1;"[..]));
        assert!(store.files("local/mine").is_ok());
        std::fs::write(root.path().join("market/vendetta/gym/app.js"), "evil()").unwrap();
        let error = store.files("vendetta/gym").err().unwrap();
        assert!(format!("{error:#}").contains("hash differs"), "{error:#}");
        assert!(split("gym").is_err());
        assert!(store.files("vendetta/none").is_err());
    }

    #[test]
    fn a_state_file_cut_short_is_kept_aside_and_the_store_opens() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        std::fs::create_dir_all(state.join("installed")).unwrap();
        std::fs::write(state.join("sources.json"), "[{\"name\": \"an").unwrap();
        std::fs::write(state.join("local.json"), "{\"x\": {\"chat\": null}}").unwrap();
        let store = store(root.path(), Fake::default());
        assert!(store.locals.is_empty());
        let names: Vec<String> = std::fs::read_dir(&state)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with("sources.json.broken-")),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n.starts_with("local.json.broken-")),
            "{names:?}"
        );
        let instances = crate::instances::Instances::load(&state.join("instances.json"));
        assert!(instances.is_ok());
        std::fs::write(state.join("instances.json"), "{\"list\": [").unwrap();
        assert!(
            crate::instances::Instances::load(&state.join("instances.json"))
                .unwrap()
                .list
                .is_empty()
        );
    }

    #[test]
    fn the_install_pin_covers_the_whole_manifest() {
        let root = tempfile::tempdir().unwrap();
        let store = sources(root.path(), &Fake::default());
        let app = store.listed("vendetta/gym").unwrap().1.clone();
        let changes: [fn(&mut App); 5] = [
            |a| a.entry = "AGENT.md".into(),
            |a| a.agent = None,
            |a| a.version = "9".into(),
            |a| a.name = "Other".into(),
            |a| a.files[0].url = Some("https://x.example/a".into()),
        ];
        for change in changes {
            let mut changed = app.clone();
            change(&mut changed);
            assert_ne!(digest(&changed), digest(&app), "{changed:?}");
        }
    }

    #[test]
    fn a_person_s_own_apps_are_in_their_state_never_the_admin_s() {
        let admin = Paths::from_env(false);
        let person = Paths::from_env(true);
        assert_eq!(
            person.market, admin.market,
            "the shipped apps are the admin's, shared"
        );
        assert_eq!(admin.local, admin.market.join(LOCAL));
        assert_eq!(person.local, person.state.join(LOCAL));
        assert!(!person.local.starts_with(&admin.market));
    }

    #[test]
    fn a_local_folder_that_does_not_read_hides_no_other() {
        let root = tempfile::tempdir().unwrap();
        let mut store = sources(root.path(), &Fake::default());
        let local = root.path().join("market/local");
        with_assets(&local, "good");
        with_assets(&local, "bad");
        std::fs::write(local.join("bad/app.json"), "{").unwrap();
        store.read_all();
        assert!(store.listed("local/good").is_ok());
        let error = store.catalogs["local"].error.clone().unwrap();
        assert!(error.contains("bad"), "{error}");
    }

    #[test]
    fn agents_add_to_the_owner_s_own_by_higher_versions() {
        let root = tempfile::tempdir().unwrap();
        let mut store = sources(root.path(), &Fake::default());
        let made = root.path().join("made");
        with_assets(&made, "mine");
        let folder = Folder::read(&made.join("mine")).unwrap();
        assert!(
            !store
                .add_local(&folder, Adder::Chat("chat-a".into()))
                .unwrap()
        );
        assert_eq!(store.locals["mine"].by, Adder::Chat("chat-a".into()));
        assert!(store.listed("local/mine").is_ok());
        let same = store
            .add_local(&folder, Adder::Chat("chat-b".into()))
            .err()
            .unwrap();
        assert!(
            format!("{same:#}").contains("is version 1.0.0 already"),
            "{same:#}"
        );
        let manifest = made.join("mine/app.json");
        let text = std::fs::read_to_string(&manifest)
            .unwrap()
            .replace("1.0.0", "1.1.0");
        std::fs::write(&manifest, text).unwrap();
        let newer = Folder::read(&made.join("mine")).unwrap();
        assert!(
            store
                .add_local(&newer, Adder::Chat("chat-b".into()))
                .unwrap()
        );
        assert_eq!(store.listed("local/mine").unwrap().1.version, "1.1.0");
        assert_eq!(store.locals["mine"].by, Adder::Chat("chat-b".into()));
        store.remove_local("mine").unwrap();
        assert!(store.listed("local/mine").is_err() && store.locals.is_empty());
        assert!(store.remove_local("mine").is_err());
    }

    /// The publisher changes the timer's script.
    fn republish(root: &Path, fake: &Fake, script: &str) {
        std::fs::write(root.join("remote/timer/app.js"), script).unwrap();
        let index = manifest::index_of(&root.join("remote"), Some("Ana")).unwrap();
        fake.0.borrow_mut().insert(
            "https://ana.example/apps/index.json".into(),
            manifest::to_text(&index).unwrap().into_bytes(),
        );
        fake.0.borrow_mut().insert(
            "https://ana.example/apps/timer/app.js".into(),
            script.as_bytes().to_vec(),
        );
    }

    #[test]
    fn an_added_source_s_apps_run_at_once_at_its_current_version() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        assert!(
            store
                .add_source("vendetta", "https://x.example/i.json", false)
                .is_err()
        );
        assert!(
            store
                .add_source("ana", "http://ana.example/apps/index.json", false)
                .is_err()
        );
        store
            .add_source("ana", "https://ana.example/apps/index.json", false)
            .unwrap();
        assert!(store.catalogs["ana"].fetched_ms.is_some() && !store.catalogs["ana"].review);
        assert!(store.runnable("ana/timer").is_ok() && !store.waits("ana/timer"));
        assert!(!store.fetched("ana/timer"), "nothing fetched before use");
        assert!(allow_refused(&mut store));
        store.fetch_runnable("ana/timer").unwrap();
        assert!(store.fetched("ana/timer"));
        let asked = fake.1.borrow().len();
        store.fetch_runnable("ana/timer").unwrap();
        assert_eq!(fake.1.borrow().len(), asked, "cached by hash");
        assert!(store.files("ana/timer").is_ok());

        // A change runs at once: nothing waits.
        republish(root.path(), &fake, "window.x = 2;");
        store.refresh("ana").unwrap();
        assert!(!store.update_waits("ana/timer"));
        store.fetch_runnable("ana/timer").unwrap();
        assert_eq!(
            store.files("ana/timer").unwrap().get("app.js"),
            Some(&b"window.x = 2;"[..])
        );
        // A file served unlike its hash is refused.
        republish(root.path(), &fake, "window.x = 3;");
        store.refresh("ana").unwrap();
        fake.0.borrow_mut().insert(
            "https://ana.example/apps/timer/app.js".into(),
            b"window.x = 4;".to_vec(),
        );
        let refused = store.fetch_runnable("ana/timer").unwrap_err();
        assert!(
            format!("{refused:#}").contains("hash differs"),
            "{refused:#}"
        );
        assert!(store.files("ana/timer").is_err());
    }

    fn allow_refused(store: &mut Store) -> bool {
        let seen = digest(store.listed("ana/timer").unwrap().1);
        store.allow("ana/timer", &seen).is_err()
    }

    #[test]
    fn a_reviewed_source_s_app_runs_once_allowed_at_the_hashes_seen() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        assert!(store.catalogs["ana"].review && store.waits("ana/timer"));
        let refused = store.runnable("ana/timer").unwrap_err();
        assert!(
            format!("{refused:#}").contains("press Allow"),
            "{refused:#}"
        );
        assert!(store.fetch_runnable("ana/timer").is_err());
        let seen = digest(store.listed("ana/timer").unwrap().1);
        assert!(store.allow("ana/timer", "stale").is_err());
        store.allow("ana/timer", &seen).unwrap();
        assert!(store.files("ana/timer").is_ok() && !store.waits("ana/timer"));
        assert!(!store.update_waits("ana/timer"));

        // The source changes a file: the allowed version still runs, and the
        // update waits for the owner.
        republish(root.path(), &fake, "window.x = 2;");
        store.refresh("ana").unwrap();
        assert!(store.update_waits("ana/timer"));
        assert_eq!(
            store.files("ana/timer").unwrap().get("app.js"),
            Some(&b"window.x = 1;"[..])
        );

        // A file served unlike its hash fails the Allow.
        fake.0.borrow_mut().insert(
            "https://ana.example/apps/timer/app.js".into(),
            b"window.x = 3;".to_vec(),
        );
        let seen = digest(store.listed("ana/timer").unwrap().1);
        assert!(store.allow("ana/timer", &seen).is_err());

        // A reopened store keeps sources, their review, and what was allowed.
        let paths = store.paths.clone();
        let again = Store::open(paths, Vec::new(), Box::new(fake.clone())).unwrap();
        assert!(again.allowed.contains_key("ana/timer") && again.catalogs["ana"].review);
        assert!(again.catalogs["ana"].index.is_some());
        let mut again = again;
        again.remove_source("ana").unwrap();
        assert!(again.runnable("ana/timer").is_err() && again.allowed.is_empty());
    }

    #[test]
    fn review_off_runs_everything_current_and_on_keeps_what_is_in_use() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        let remote = root.path().join("remote");
        with_assets(&remote, "clock");
        let index = manifest::index_of(&remote, Some("Ana")).unwrap();
        for file in &index.apps.iter().find(|a| a.id == "clock").unwrap().files {
            fake.0.borrow_mut().insert(
                format!("https://ana.example/apps/clock/{}", file.path),
                std::fs::read(remote.join("clock").join(&file.path)).unwrap(),
            );
        }
        republish(root.path(), &fake, "window.x = 1;");
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        assert!(store.waits("ana/timer") && store.waits("ana/clock"));

        store.set_review("ana", false, &[]).unwrap();
        assert!(store.runnable("ana/timer").is_ok() && store.runnable("ana/clock").is_ok());
        assert!(!store.waits("ana/timer"));

        // On again: the app in use stays allowed at the version listed now; the other waits.
        store
            .set_review("ana", true, &["ana/timer".into(), "vendetta/gym".into()])
            .unwrap();
        assert!(store.runnable("ana/timer").is_ok() && !store.update_waits("ana/timer"));
        assert!(store.waits("ana/clock") && store.runnable("ana/clock").is_err());
        assert!(store.fetched("ana/timer"));
        republish(root.path(), &fake, "window.x = 2;");
        store.refresh("ana").unwrap();
        assert!(store.update_waits("ana/timer"));

        // Off: everything current runs, and nothing waits.
        store.set_review("ana", false, &[]).unwrap();
        assert!(!store.update_waits("ana/timer") && store.allowed.is_empty());
        store.fetch_runnable("ana/timer").unwrap();
        assert_eq!(
            store.files("ana/timer").unwrap().get("app.js"),
            Some(&b"window.x = 2;"[..])
        );
        assert!(store.set_review("vendetta", true, &[]).is_err());
        assert!(store.set_review("none", true, &[]).is_err());
    }
}
