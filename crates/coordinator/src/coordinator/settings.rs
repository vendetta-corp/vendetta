//! What `coordinator.toml` gives every joined worker: its `[[shared]]`
//! settings and `[[placement]]` rules, reread with `master_worker`, a new
//! version whenever they change, which `session.rs` sends each link
//! (`shared_settings`): of the entries, those that select its worker.

use super::registry::Registry;
use std::{collections::HashSet, path::PathBuf, sync::Mutex};
use vendetta_base::settings::{
    placement::{Rule, no_agents_on},
    shared::Entry,
};

pub struct SharedSettings {
    config: PathBuf,
    /// Its rules end with [`no_agents_on`] for `closed`.
    held: Mutex<Held>,
    /// The worker no agent may start on, by name.
    closed: Mutex<Option<String>>,
    /// [`runs_itself`] as the process started them: its plugins do not change until it restarts.
    own: HashSet<String>,
    /// Whether a worker's plugin is on in `coordinator.toml`.
    has_worker: Mutex<bool>,
    public_url: Mutex<Option<String>>,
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
        toml::Value::Table(config.coordinator_plugins()).try_into();
    (plugins.unwrap_or_default().iter())
        .filter(|(name, plugin)| {
            plugin.enabled && plugin.manifest(name).runs == vendetta_plugins::Runs::Once
        })
        .map(|(name, _)| name.clone())
        .collect()
}

impl SharedSettings {
    pub fn new(config: PathBuf, entries: Vec<Entry>, placement: Vec<Rule>) -> Self {
        let (own, has_worker) = super::Config::load_tolerant(&config)
            .map(|loaded| (runs_itself(&loaded), loaded.has_enabled_worker_plugins()))
            .unwrap_or_default();
        Self {
            config,
            held: Mutex::new(Held {
                version: super::now_ms() as u64,
                entries,
                placement,
            }),
            closed: Mutex::default(),
            own,
            has_worker: Mutex::new(has_worker),
            public_url: Mutex::default(),
        }
    }

    /// Rereads them; a config that does not read changes nothing, nor one
    /// that reads empty, as one rewritten in place can mid-write.
    pub fn refresh(&self, registry: &Registry) {
        self.reread(registry);
        self.close(registry);
    }

    fn reread(&self, registry: &Registry) {
        let written =
            std::fs::read_to_string(&self.config).is_ok_and(|text| !text.trim().is_empty());
        if !written {
            return;
        }
        match super::Config::load_tolerant(&self.config) {
            Ok(config) => {
                *self.has_worker.lock().unwrap() = config.has_enabled_worker_plugins();
                registry.let_agents_here(config.coordinator.agents);
                *self.public_url.lock().unwrap() = config.coordinator.public_url;
                self.take(config.shared, config.placement);
            }
            Err(error) => eprintln!("Coordinator: coordinator.toml: {error:#}"),
        }
    }

    pub(super) fn runs_itself(&self) -> HashSet<String> {
        self.own.clone()
    }

    /// Whether `coordinator.toml` asks for a worker on this computer: a plugin that is on runs
    /// there, or agents may.
    pub fn needs_worker(&self, registry: &Registry) -> bool {
        registry.agents_here() || self.has_enabled_worker_plugins()
    }

    /// `[coordinator] public_url`, as last read.
    pub fn public_url(&self) -> Option<String> {
        self.public_url.lock().unwrap().clone()
    }

    /// Whether `coordinator.toml` has any enabled plugin table for the coordinator's computer's worker.
    pub fn has_enabled_worker_plugins(&self) -> bool {
        *self.has_worker.lock().unwrap()
    }

    /// `entries` and `placement` as they are now: a new version when they
    /// changed.
    pub fn take(&self, entries: Vec<Entry>, mut placement: Vec<Rule>) {
        let closed = self.closed.lock().unwrap();
        placement.extend(closed.as_deref().map(no_agents_on));
        let mut held = self.held.lock().unwrap();
        if held.entries != entries || held.placement != placement {
            *held = Held {
                version: (super::now_ms() as u64).max(held.version + 1),
                entries,
                placement,
            };
        }
    }

    /// Ends the rules with one that keeps agents off the worker `registry` names, so no
    /// rule of the owner's opens it. Before each link is told them: a worker that just
    /// joined hears it with its first.
    pub fn close(&self, registry: &Registry) {
        let named = registry.without_agents().and_then(|id| registry.name(&id));
        let mut closed = self.closed.lock().unwrap();
        if *closed == named {
            return;
        }
        let mut held = self.held.lock().unwrap();
        if closed.is_some() {
            held.placement.pop();
        }
        held.placement.extend(named.as_deref().map(no_agents_on));
        held.version = (super::now_ms() as u64).max(held.version + 1);
        *closed = named;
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
        let registry = Registry::open(
            temp.path().join("workers.json"),
            vendetta_protocol::BuildInfo::default(),
            Box::new(|_| ()),
        )
        .unwrap();
        let first = settings.version();
        settings.refresh(&registry);
        let second = settings.version();
        assert!(second > first);
        assert_eq!(settings.held().entries.len(), 1);
        settings.refresh(&registry);
        assert_eq!(settings.version(), second);
        // Mid-write or invalid: kept.
        std::fs::write(&path, "").unwrap();
        settings.refresh(&registry);
        std::fs::write(&path, "[[shared]]\nsettings.worker.tags = ['x']\n").unwrap();
        settings.refresh(&registry);
        assert_eq!(settings.version(), second);
        std::fs::write(&path, "[[placement]]\ndeny = '*'\n").unwrap();
        settings.refresh(&registry);
        assert!(settings.version() > second);
        assert!(settings.held().entries.is_empty());
        assert_eq!(settings.held().placement.len(), 1);
        // Turned on after the start, the process does not run it: a worker may.
        std::fs::write(&path, "[plugins.webhooks]\n").unwrap();
        settings.refresh(&registry);
        assert!(settings.runs_itself().is_empty());
        let again = SharedSettings::new(path, Vec::new(), Vec::new());
        assert!(again.runs_itself().contains("webhooks"));
    }

    #[test]
    fn no_agent_starts_on_the_coordinators_own_worker_until_the_config_says_so() {
        use vendetta_base::placement::{Choices, Origin, Place, Rules, verdict};
        use vendetta_base::settings::placement::{Kind, Os};
        use vendetta_protocol::rpc::coordinator::Join;
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("closed-worker");
        instance.set_var("XDG_STATE_HOME", temp.path());
        instance.run(|| {
            let path = temp.path().join("coordinator.toml");
            let rules = "[[placement]]\ndeny = 'omp'\n[[placement]]\nallow = '*'\non = { worker = 'hub' }\n";
            std::fs::write(&path, rules).unwrap();
            let settings = SharedSettings::new(path.clone(), Vec::new(), Vec::new());
            let registry = Registry::open(
                temp.path().join("workers.json"),
                vendetta_protocol::BuildInfo::default(),
                Box::new(|_| ()),
            )
            .unwrap();
            let denied = |worker: &str, kind| {
                let place = Place {
                    name: worker.into(),
                    worker: worker.into(),
                    os: Os::Linux,
                    tags: Vec::new(),
                    kind,
                };
                let held = settings.held_for(worker, "linux", &[]);
                let rules = Rules {
                    rules: &held.placement,
                    origin: Origin::Coordinator,
                };
                verdict(rules, &place, "claude", &Choices::default()).denied
            };
            settings.refresh(&registry);
            let mut version = settings.version();
            let mut moved = || {
                settings.refresh(&registry);
                let before = std::mem::replace(&mut version, settings.version());
                settings.refresh(&registry);
                assert_eq!(settings.version(), version, "nothing changed");
                version > before
            };
            assert!(!moved());
            assert_eq!(denied("hub", Kind::Host), None);

            let key = |byte: u8| {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.encode([byte; 32])
            };
            let join = |name: &str, byte| {
                let asked = Join {
                    name: name.into(),
                    identity_pub: key(byte),
                    seal_pub: key(byte + 1),
                    ..Join::default()
                };
                super::super::enroll::enroll_own(&registry, asked).unwrap()
            };
            join("desk", 1);
            assert!(!moved(), "a worker elsewhere");
            let hub = join("hub", 3);
            let kept = vendetta_base::enrollment::Enrollment {
                worker_id: hub.worker_id.clone(),
                token: hub.token,
            };
            let enrollment = vendetta_base::enrollment::directory().join("enrollment.json");
            vendetta_protocol_rt::write_private(&enrollment, &serde_json::to_vec(&kept).unwrap())
                .unwrap();
            assert!(moved());
            for kind in [Kind::Host, Kind::Sandbox] {
                let reason = denied("hub", kind).expect("the owner's allow does not open it");
                assert!(reason.contains("[coordinator] agents = true"), "{reason}");
            }
            assert_eq!(denied("desk", Kind::Host), None);

            std::fs::write(&path, format!("[coordinator]\nagents = true\n{rules}")).unwrap();
            assert!(moved());
            assert_eq!(denied("hub", Kind::Host), None);
            assert_eq!(settings.held().placement.len(), 2);
            std::fs::write(&path, rules).unwrap();
            assert!(moved() && denied("hub", Kind::Host).is_some());
            registry.remove(&hub.worker_id, true).unwrap();
            assert!(moved() && denied("hub", Kind::Host).is_none());
        });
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
