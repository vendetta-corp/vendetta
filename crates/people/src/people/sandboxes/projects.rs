//! The sandbox projects: `sandboxes/projects.json` in the state directory,
//! `{NAME: {repo, memory?, runtime?, cpus?, disk?, origin, created_ms}}`, written only by the worker's
//! methods and `vendetta sandbox project`, under a lock.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const FILE: &str = "projects.json";
const LOCK: &str = "projects.lock";
const MAX_BYTES: u64 = 1024 * 1024;
/// The most sandbox projects one person keeps.
const LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Existing,
    New,
    Clone,
    /// A sandbox of a host's own Vendetta (`vendetta sandbox attach`).
    Attached,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub repo: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
    pub origin: Origin,
    pub created_ms: i64,
    /// A clone's URL, so a create cut off before its clone can finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Its create is under way: set as it begins, cleared once it ends, done
    /// or failed. Still set with no create running, one was cut off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub creating: bool,
    /// The host it runs on (`[hosts]`), else this host.
    #[serde(default, rename = "host", skip_serializing_if = "Option::is_none")]
    pub on_host: Option<String>,
    /// The owner's tags for its sandbox (`sandbox project set --tags`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// An attached sandbox's clone, as its host names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone: Option<PathBuf>,
    /// Its provisioner (`--runtime`), else `[sandboxes] runtime`'s when it
    /// is made; never changed once anything of it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// A VM sandbox's vCPUs and OS disk, else `[vms]`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<String>,
}

pub type Projects = BTreeMap<String, Entry>;

/// The folder sandboxes' files live in, made private: one made before it was
/// is closed again, when it is this user's own folder.
pub fn directory(state: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let directory = state.join("sandboxes");
    vendetta_protocol_rt::private_state_directory(state)?;
    if let Ok(meta) = std::fs::symlink_metadata(&directory)
        && meta.is_dir()
        && meta.uid() == vendetta_protocol_rt::process::uid()
        && meta.mode() & 0o077 != 0
    {
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
    }
    vendetta_protocol_rt::private_state_directory(&directory)?;
    Ok(directory)
}

/// Every sandbox project; none when the file does not exist yet.
pub fn read(state: &Path) -> Result<Projects> {
    vendetta_protocol_rt::load_state(
        &state.join("sandboxes"),
        FILE,
        MAX_BYTES,
        "sandboxes/projects.json exceeds its size limit",
        "Invalid sandboxes/projects.json",
    )
}

/// Changes the list under its lock and saves it when it changed.
pub fn update<T>(state: &Path, change: impl FnOnce(&mut Projects) -> Result<T>) -> Result<T> {
    let directory = directory(state)?;
    let lock = vendetta_protocol_rt::open_state_file(&directory, LOCK, true)?;
    lock.lock()?;
    let before = read(state)?;
    let mut projects = before.clone();
    let result = change(&mut projects)?;
    if projects != before {
        ensure!(projects.len() <= LIMIT, "Too many sandbox projects");
        vendetta_base::files::write_replacing(
            &directory.join(FILE),
            &format!("{}\n", serde_json::to_string_pretty(&projects)?),
            0o600,
        )?;
    }
    Ok(result)
}

/// All sandbox `name` holds is about to go: made again under its name it is
/// another sandbox, which its record's time says. No record, nothing to say.
pub fn renew(state: &Path, name: &str, now_ms: i64) -> Result<()> {
    update(state, |projects| {
        if let Some(entry) = projects.get_mut(name) {
            entry.created_ms = now_ms.max(entry.created_ms + 1);
        }
        Ok(())
    })
}

/// The settings' projects, as sandboxes are made from them.
pub(crate) fn as_settings(projects: &Projects) -> BTreeMap<String, super::Project> {
    projects
        .iter()
        .map(|(name, entry)| {
            (
                name.clone(),
                super::Project {
                    repo: entry.repo.clone(),
                    memory: entry.memory.clone(),
                    on_host: entry.on_host.clone(),
                    tags: entry.tags.clone(),
                    attached: (entry.origin == Origin::Attached)
                        .then(|| entry.clone.clone().unwrap_or_default()),
                    runtime: entry.runtime.clone(),
                    cpus: entry.cpus,
                    disk: entry.disk.clone(),
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_list_is_private_and_kept_whole() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        assert!(read(&state).unwrap().is_empty());
        // A folder an earlier version left open is closed.
        std::fs::create_dir_all(state.join("sandboxes")).unwrap();
        std::fs::set_permissions(
            state.join("sandboxes"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        update(&state, |projects| {
            projects.insert(
                "groceries".into(),
                Entry {
                    repo: "/home/a/projects/groceries".into(),
                    memory: None,
                    origin: Origin::New,
                    created_ms: 1,
                    url: None,
                    creating: false,
                    on_host: None,
                    tags: Vec::new(),
                    clone: None,
                    runtime: None,
                    cpus: None,
                    disk: None,
                },
            );
            Ok(())
        })
        .unwrap();
        let read_back = read(&state).unwrap();
        assert_eq!(read_back["groceries"].origin, Origin::New);
        // Emptied, it is another one, also when the clock stepped back since.
        for (now_ms, created_ms) in [(5, 5), (3, 6)] {
            renew(&state, "groceries", now_ms).unwrap();
            assert_eq!(read(&state).unwrap()["groceries"].created_ms, created_ms);
        }
        renew(&state, "gone", 9).unwrap();
        assert!(!read(&state).unwrap().contains_key("gone"));
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&state.join("sandboxes")), 0o700);
        assert_eq!(mode(&state.join("sandboxes/projects.json")), 0o600);
        let settings = as_settings(&read_back);
        assert_eq!(
            settings["groceries"].repo,
            Path::new("/home/a/projects/groceries")
        );
    }
}
