//! The library the coordinator's tools plugin keeps (docs/skills-and-tools.md),
//! or this plugin on a worker with no coordinator: entries in `library.json`
//! with each skill's files in the content-addressed store, the built-in
//! skills, the manifest every worker is told, and the changes the owner's
//! worker asks for (`serve`). A worker's plugin takes the manifest and
//! the skills' files from the coordinator's (`consume`).
pub mod builtin;
pub mod consume;
pub mod live;
pub mod serve;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use vendetta_library::{
    File,
    discover::valid_name,
    entries::{Library, Live, Manifest, McpEntry, SkillEntry},
    files,
    store::Store,
};

/// Where the plugin keeps its library: `<state>/tools`.
pub fn dir() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("tools")
}

/// The references the library's servers read, which the owner confirms.
pub fn references(library: &Library) -> Vec<(String, String)> {
    library
        .mcp
        .iter()
        .flat_map(|server| {
            server
                .headers
                .values()
                .chain(
                    server
                        .client
                        .iter()
                        .filter_map(|client| client.secret.as_ref()),
                )
                .flat_map(|value| vendetta_library::mcp::references_in(value))
                .map(|reference| (reference.to_owned(), format!("mcp:{}", server.name)))
        })
        .collect()
}

/// What a skill's `put` is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Put {
    /// A new name: refused when it is in the library.
    Install,
    /// An installed name, from the same source.
    Update,
}

/// The owner's worker asking for a skill to be kept.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PutSkill {
    pub name: String,
    pub mode: Put,
    #[serde(default)]
    pub description: String,
    pub source: Option<String>,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    pub commit: Option<String>,
    /// The folder read live, on the worker that asked.
    pub live_path: Option<String>,
    /// The hash the files must have.
    pub hash: Option<String>,
}

/// One server's state as the gateway has it, told to every computer's tools
/// plugin: why it does not serve, and the tools it last listed.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ServerState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

pub struct Service {
    dir: PathBuf,
    pub store: Arc<Store>,
    library: Mutex<Library>,
    changed: (Mutex<u64>, Condvar),
}

impl Service {
    pub fn open(dir: &Path) -> Result<Arc<Self>> {
        std::fs::create_dir_all(dir)?;
        let mut library = Library::load(&dir.join("library.json"))?;
        // Which library this is, so that an older or another one is never
        // granted in its place.
        if library.id.is_empty() {
            library.id = vendetta_protocol_rt::process::uuid()?;
            library.save(&dir.join("library.json"))?;
        }
        let service = Arc::new(Self {
            dir: dir.to_path_buf(),
            store: Arc::new(Store::new(dir.join("store"))),
            library: Mutex::new(library),
            changed: (Mutex::new(0), Condvar::new()),
        });
        for (_, files) in builtin::skills() {
            service.store.put(&files, None)?;
        }
        service.forget_unused();
        Ok(service)
    }

    fn path(&self) -> PathBuf {
        self.dir.join("library.json")
    }

    /// The library as workers and the owner see it: the built-in skills,
    /// then the owner's.
    pub fn view(&self) -> Library {
        let mut view = self.library.lock().unwrap().clone();
        let mut skills: Vec<SkillEntry> = builtin::skills()
            .into_iter()
            .map(|(name, files)| {
                let text = String::from_utf8_lossy(&files[0].bytes).into_owned();
                SkillEntry {
                    name: name.to_owned(),
                    hash: files::hash(&files),
                    bytes: files::total(&files),
                    description: vendetta_library::discover::frontmatter(&text).1,
                    source: None,
                    git_ref: None,
                    commit: None,
                    live: None,
                    builtin: true,
                    installed_ms: 0,
                }
            })
            .collect();
        skills.append(&mut view.skills);
        view.skills = skills;
        view
    }

    pub fn manifest(&self) -> Manifest {
        self.view().manifest()
    }

    /// Adds and removes what the owner's own agents skip.
    pub fn set_skip(&self, add: &[String], remove: &[String]) -> Result<Vec<String>> {
        let mut library = self.library.lock().unwrap();
        library.set_skip(add, remove)?;
        library.save(&self.path())?;
        let skip = library.skip.clone();
        drop(library);
        self.touch();
        Ok(skip)
    }

    /// The files kept under `hash`, which a worker asks for by it.
    pub fn files(&self, hash: &str) -> Result<Vec<File>> {
        self.store.read(hash)
    }

    fn touch(&self) {
        let (lock, wake) = &self.changed;
        *lock.lock().unwrap() += 1;
        wake.notify_all();
    }

    /// Waits until something changed since `seen`, or `wait` passes.
    pub fn wait_change(&self, seen: u64, wait: Duration) -> u64 {
        let (lock, wake) = &self.changed;
        let mut now = lock.lock().unwrap();
        if *now == seen {
            now = wake.wait_timeout(now, wait).unwrap().0;
        }
        *now
    }

    pub fn tick(&self) -> u64 {
        *self.changed.0.lock().unwrap()
    }

    /// Every hash an entry holds, which the store keeps.
    fn forget_unused(&self) {
        let keep: BTreeSet<String> = self
            .view()
            .skills
            .iter()
            .map(|skill| skill.hash.clone())
            .collect();
        self.store.keep_only(&keep);
    }

    /// Keeps a skill's files and its entry. `from` is the worker asking, as
    /// the coordinator names it; a live skill belongs to it.
    pub fn put_skill(&self, from: &str, request: &PutSkill, files: &[File]) -> Result<SkillEntry> {
        ensure!(
            valid_name(&request.name),
            "{}: not a skill name",
            request.name
        );
        ensure!(
            !builtin::is(&request.name),
            "{} is built in: Vendetta keeps it",
            request.name
        );
        let hash = self.store.put(files, request.hash.as_deref())?;
        let mut library = self.library.lock().unwrap();
        let before = library.skill(&request.name).cloned();
        match (request.mode, &before) {
            (Put::Install, Some(_)) => bail!("{} is already in the library", request.name),
            (Put::Update, None) => bail!("{} is not in the library", request.name),
            (Put::Update, Some(before)) => ensure!(
                before.source == request.source
                    && before.live.is_some() == request.live_path.is_some(),
                "{} comes from another source: remove it first",
                request.name
            ),
            (Put::Install, None) => {}
        }
        let entry = SkillEntry {
            name: request.name.clone(),
            hash,
            bytes: files::total(files),
            description: request.description.clone(),
            source: request.source.clone(),
            git_ref: request.git_ref.clone(),
            commit: request.commit.clone(),
            live: request.live_path.as_ref().map(|path| Live {
                worker: from.to_owned(),
                path: path.clone(),
            }),
            builtin: false,
            installed_ms: vendetta_protocol::now_ms_i64(),
        };
        library.put_skill(entry.clone());
        library.save(&self.path())?;
        drop(library);
        self.forget_unused();
        self.touch();
        Ok(entry)
    }

    /// A live skill's new files, from the worker that holds its folder.
    pub fn put_live(&self, from: &str, name: &str, files: &[File]) -> Result<()> {
        let entry = self
            .library
            .lock()
            .unwrap()
            .skill(name)
            .cloned()
            .with_context(|| format!("No skill {name}"))?;
        let live = entry
            .live
            .with_context(|| format!("{name} is not a live skill"))?;
        ensure!(
            live.worker == from,
            "{name} is read live on {}",
            live.worker
        );
        let request = PutSkill {
            name: name.to_owned(),
            mode: Put::Update,
            description: entry.description,
            source: None,
            git_ref: None,
            commit: None,
            live_path: Some(live.path),
            hash: None,
        };
        self.put_skill(from, &request, files).map(drop)
    }

    pub fn add_mcp(&self, mut entry: McpEntry) -> Result<McpEntry> {
        entry.installed_ms = vendetta_protocol::now_ms_i64();
        let mut library = self.library.lock().unwrap();
        library.add_mcp(entry.clone())?;
        library.save(&self.path())?;
        drop(library);
        self.touch();
        Ok(entry)
    }

    /// Marks `name` signed in (or not).
    pub fn set_oauth(&self, name: &str, signed_in: bool) -> Result<McpEntry> {
        let mut library = self.library.lock().unwrap();
        let entry = library
            .mcp
            .iter_mut()
            .find(|server| server.name == name)
            .with_context(|| format!("No server {name}"))?;
        entry.oauth = signed_in;
        let entry = entry.clone();
        library.revision += 1;
        library.save(&self.path())?;
        drop(library);
        self.touch();
        Ok(entry)
    }

    pub fn remove_mcp(&self, name: &str) -> Result<()> {
        let mut library = self.library.lock().unwrap();
        library.remove_mcp(name)?;
        library.save(&self.path())?;
        drop(library);
        self.touch();
        Ok(())
    }

    pub fn remove_skill(&self, name: &str) -> Result<()> {
        ensure!(!builtin::is(name), "{name} is built in: Vendetta keeps it");
        let mut library = self.library.lock().unwrap();
        library.remove_skill(name)?;
        library.save(&self.path())?;
        drop(library);
        self.forget_unused();
        self.touch();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
