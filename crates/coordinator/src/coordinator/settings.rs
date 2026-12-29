//! What `coordinator.toml` gives every joined worker: its `[[shared]]`
//! settings and `[[placement]]` rules, reread with `master_worker`, a new
//! version whenever they change, which `session.rs` sends each link
//! (`shared_settings`): of the entries, those that select its worker.

use std::{collections::HashSet, path::PathBuf, sync::Mutex};
use vendetta_base::settings::{placement::Rule, shared::Entry};

pub struct SharedSettings {
    config: PathBuf,
    held: Mutex<Held>,
    worker_leases: Mutex<(HashSet<String>, bool)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub version: u64,
    pub entries: Vec<Entry>,
    pub placement: Vec<Rule>,
}

/// The lease jobs of enabled worker plugins configured in `coordinator.toml`
/// (every plugin outside `COORDINATOR_PLUGINS` that declares a `lease`).
pub fn worker_lease_jobs(config: &super::Config) -> HashSet<String> {
    let Ok(plugins): Result<vendetta_plugins::Plugins, _> =
        toml::Value::Table(config.worker_plugins()).try_into()
    else {
        return HashSet::new();
    };
    plugins
        .iter()
        .filter(|(_, plugin)| plugin.enabled)
        .filter_map(|(name, plugin)| plugin.lease_job(name))
        .collect()
}

impl SharedSettings {
    pub fn new(config: PathBuf, entries: Vec<Entry>, placement: Vec<Rule>) -> Self {
        let (jobs, has_worker) = super::Config::load_tolerant(&config)
            .map(|loaded| {
                (
                    worker_lease_jobs(&loaded),
                    loaded.has_enabled_worker_plugins(),
                )
            })
            .unwrap_or_default();
        Self {
            config,
            held: Mutex::new(Held {
                version: super::now_ms() as u64,
                entries,
                placement,
            }),
            worker_leases: Mutex::new((jobs, has_worker)),
        }
    }

    /// Rereads them; a config that does not read changes nothing, nor one
    /// that reads empty, as one rewritten in place can mid-write.
    pub fn refresh(&self) {
        let written =
            std::fs::read_to_string(&self.config).is_ok_and(|text| !text.trim().is_empty());
        if !written {
            return;
        }
        match super::Config::load_tolerant(&self.config) {
            Ok(config) => {
                *self.worker_leases.lock().unwrap() = (
                    worker_lease_jobs(&config),
                    config.has_enabled_worker_plugins(),
                );
                self.take(config.shared, config.placement);
            }
            Err(error) => eprintln!("Coordinator: coordinator.toml: {error:#}"),
        }
    }

    /// The lease jobs configured for the coordinator's computer's worker in `coordinator.toml`.
    pub fn worker_lease_jobs(&self) -> HashSet<String> {
        self.worker_leases.lock().unwrap().0.clone()
    }

    /// Whether `coordinator.toml` has any enabled plugin table for the coordinator's computer's worker.
    pub fn has_enabled_worker_plugins(&self) -> bool {
        self.worker_leases.lock().unwrap().1
    }

    /// `entries` and `placement` as they are now: a new version when they
    /// changed.
    pub fn take(&self, entries: Vec<Entry>, placement: Vec<Rule>) {
        let mut held = self.held.lock().unwrap();
        if held.entries != entries || held.placement != placement {
            *held = Held {
                version: (super::now_ms() as u64).max(held.version + 1),
                entries,
                placement,
            };
        }
    }

    pub fn version(&self) -> u64 {
        self.held.lock().unwrap().version
    }

    pub fn held(&self) -> Held {
        self.held.lock().unwrap().clone()
    }

    /// What they are for a worker named `name`, on `os`, tagged `tags`: the
    /// entries that select it alone, and every rule.
    pub fn held_for(&self, name: &str, os: &str, tags: &[String]) -> Held {
        let held = self.held.lock().unwrap();
        let entries = held.entries.iter();
        Held {
            version: held.version,
            entries: entries
                .filter(|entry| entry.selects(name, os, tags))
                .cloned()
                .collect(),
            placement: held.placement.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_coordinator_toml_is_a_new_version() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("coordinator.toml");
        std::fs::write(&path, "[[shared]]\nsettings.icons = 'nerd'\n").unwrap();
        let settings = SharedSettings::new(path.clone(), Vec::new(), Vec::new());
        let first = settings.version();
        settings.refresh();
        let second = settings.version();
        assert!(second > first);
        assert_eq!(settings.held().entries.len(), 1);
        settings.refresh();
        assert_eq!(settings.version(), second);
        // Mid-write or invalid: kept.
        std::fs::write(&path, "").unwrap();
        settings.refresh();
        std::fs::write(&path, "[[shared]]\nsettings.worker.tags = ['x']\n").unwrap();
        settings.refresh();
        assert_eq!(settings.version(), second);
        std::fs::write(&path, "[[placement]]\ndeny = '*'\n").unwrap();
        settings.refresh();
        assert!(settings.version() > second);
        assert!(settings.held().entries.is_empty());
        assert_eq!(settings.held().placement.len(), 1);
    }

    #[test]
    fn a_worker_is_told_the_entries_that_select_it() {
        let config = super::super::Config::parse(
            "[[shared]]\nsettings.harnesses.claude.env.FOR = 'all'\n\
             [[shared]]\non = { worker = 'a' }\nsettings.harnesses.claude.env.FOR = 'a'\n\
             [[shared]]\non = { os = 'macos' }\nsettings.harnesses.claude.env.FOR = 'macos'\n\
             [[shared]]\non = { tag = 'gpu', os = 'linux' }\nsettings.harnesses.claude.env.FOR = 'gpu'\n\
             [[placement]]\ndeny = '*'\n",
        )
        .unwrap();
        let settings = SharedSettings::new(PathBuf::new(), config.shared, config.placement);
        let told = |name: &str, os: &str, tags: &[&str]| -> Vec<String> {
            let tags: Vec<String> = tags.iter().map(|tag| (*tag).to_owned()).collect();
            let held = settings.held_for(name, os, &tags);
            assert_eq!(
                (held.version, held.placement.len()),
                (settings.version(), 1)
            );
            let entries = held.entries.iter();
            entries
                .map(|entry| &entry.settings["harnesses"]["claude"]["env"]["FOR"])
                .map(|whom| whom.as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(told("a", "linux", &[]), ["all", "a"]);
        assert_eq!(told("b", "macos", &["gpu"]), ["all", "macos"]);
        assert_eq!(told("b", "linux", &["gpu"]), ["all", "gpu"]);
    }
}
