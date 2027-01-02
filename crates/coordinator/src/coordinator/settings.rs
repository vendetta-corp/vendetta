//! What `coordinator.toml` gives every joined worker: its `[[shared]]`
//! settings and `[[placement]]` rules, reread with `master_worker`, a new
//! version whenever they change, which `session.rs` sends each link
//! (`shared_settings`): of the entries, those that select its worker.

use std::{collections::HashSet, path::PathBuf, sync::Mutex};
use vendetta_base::settings::{placement::Rule, shared::Entry};

pub struct SharedSettings {
    config: PathBuf,
    held: Mutex<Held>,
    /// [`runs_itself`] as the process started them: its plugins do not change until it restarts.
    own: HashSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub version: u64,
    pub entries: Vec<Entry>,
    pub placement: Vec<Rule>,
}

/// The plugins that run once which the coordinator's own process runs, by
/// `coordinator.toml`: no worker is granted them.
fn runs_itself(config: &super::Config) -> HashSet<String> {
    let plugins: Result<vendetta_plugins::Plugins, _> =
        toml::Value::Table(config.plugins.clone()).try_into();
    (plugins.unwrap_or_default().iter())
        .filter(|(name, plugin)| {
            // A computer serves the proxies.
            !super::proxies::HELD.contains(&name.as_str())
                && plugin.enabled
                && plugin.manifest(name).runs == vendetta_plugins::Runs::Once
        })
        .map(|(name, _)| name.clone())
        .collect()
}

impl SharedSettings {
    pub fn new(config: PathBuf, entries: Vec<Entry>, placement: Vec<Rule>) -> Self {
        let own = super::Config::load(&config)
            .map(|loaded| runs_itself(&loaded))
            .unwrap_or_default();
        Self {
            config,
            held: Mutex::new(Held {
                version: super::now_ms() as u64,
                entries,
                placement,
            }),
            own,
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
        match super::Config::load(&self.config) {
            Ok(config) => self.take(config.shared, config.placement),
            Err(error) => eprintln!("Coordinator: coordinator.toml: {error:#}"),
        }
    }

    pub(super) fn runs_itself(&self) -> HashSet<String> {
        self.own.clone()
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
        // Turned on after the start, the process does not run it: a worker may.
        std::fs::write(&path, "[plugins.webhooks]\n").unwrap();
        settings.refresh();
        assert!(settings.runs_itself().is_empty());
        let again = SharedSettings::new(path, Vec::new(), Vec::new());
        assert!(again.runs_itself().contains("webhooks"));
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
