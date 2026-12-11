//! What `coordinator.toml` gives every joined worker: its `[[shared]]`
//! settings and `[[placement]]` rules, reread with `master_worker`, a new
//! version whenever they change, which `serve.rs` sends each link
//! (`shared_settings`).

use std::{path::PathBuf, sync::Mutex};
use vendetta_base::settings::{placement::Rule, shared::Entry};

pub struct SharedSettings {
    config: PathBuf,
    held: Mutex<Held>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub version: u64,
    pub entries: Vec<Entry>,
    pub placement: Vec<Rule>,
}

impl SharedSettings {
    pub fn new(config: PathBuf, entries: Vec<Entry>, placement: Vec<Rule>) -> Self {
        Self {
            config,
            held: Mutex::new(Held {
                version: super::now_ms() as u64,
                entries,
                placement,
            }),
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
        std::fs::write(&path, "[[shared]]\nsettings.launch.window = ['x']\n").unwrap();
        settings.refresh();
        assert_eq!(settings.version(), second);
        std::fs::write(&path, "[[placement]]\ndeny = '*'\n").unwrap();
        settings.refresh();
        assert!(settings.version() > second);
        assert!(settings.held().entries.is_empty());
        assert_eq!(settings.held().placement.len(), 1);
    }
}
