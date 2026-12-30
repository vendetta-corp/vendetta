//! Which worker runs the Master (docs/coordinator.md, "The Master"):
//! `[coordinator] master_worker` when it names an enrolled worker, else the
//! first worker enrolled. The one place this is decided: the link tells
//! each worker at hello and again when it changes, leases go to the same
//! worker first, and calls for the Master go there. The coordinator rereads
//! its config, so a change of `master_worker` moves the Master with no restart.

use super::{MasterWorker, registry::Registry};
use std::{path::PathBuf, sync::Mutex, time::Duration};

pub struct Master {
    config: PathBuf,
    configured: Mutex<Option<String>>,
    /// `[[placement]]`: a worker whose rules deny its Master's harness is skipped.
    placement: Mutex<Vec<vendetta_base::settings::placement::Rule>>,
}

impl Master {
    pub fn new(config: PathBuf, configured: Option<String>) -> Self {
        Self {
            placement: Mutex::new(
                super::Config::load(&config)
                    .map(|config| config.placement)
                    .unwrap_or_default(),
            ),
            config,
            configured: Mutex::new(configured),
        }
    }

    /// Rereads `master_worker`; a config that does not read changes nothing,
    /// nor one that reads empty, as one rewritten in place can between its
    /// truncation and its write: the Master would move to the first worker and
    /// back.
    pub fn refresh(&self) {
        let written =
            std::fs::read_to_string(&self.config).is_ok_and(|text| !text.trim().is_empty());
        if !written {
            return;
        }
        if let Ok(config) = super::Config::load(&self.config) {
            *self.configured.lock().unwrap() = config.coordinator.master_worker;
            *self.placement.lock().unwrap() = config.placement;
        }
    }

    /// Says once that `master_worker` names the coordinator's own computer while no agent may
    /// start there; `said` is whether it did.
    pub fn note_closed(&self, registry: &Registry, said: &mut bool) {
        let closed = registry.without_agents().and_then(|id| registry.name(&id));
        let named = closed.filter(|name| self.configured().as_ref() == Some(name));
        if let Some(name) = named.as_ref().filter(|_| !*said) {
            eprintln!(
                "Coordinator: the Master runs elsewhere: master_worker names {name}, where agents start only with `[coordinator] agents = true`"
            );
        }
        *said = named.is_some();
    }

    /// `master_worker` as configured, by name.
    pub fn configured(&self) -> Option<String> {
        self.configured.lock().unwrap().clone()
    }

    /// The worker that runs the Master now: the configured one while it is
    /// enrolled, else none; with none configured, the first enrolled. One
    /// whose placement rules deny its Master's harness is skipped for the
    /// first enrolled that allows it, as is the coordinator's own computer while
    /// `[coordinator] agents` is off.
    pub fn resolve(&self, registry: &Registry) -> Option<MasterWorker> {
        let records = registry.records();
        let rules = self.placement.lock().unwrap().clone();
        // By id: `allows` passes one that told no harness.
        let without_agents = registry.without_agents();
        let allowed = |record: &&super::registry::Record| {
            record.provisioned_by.is_none()
                && without_agents.as_ref() != Some(&record.id)
                && allows(&rules, record)
        };
        let chosen = match self.configured() {
            Some(name) => {
                let named = records.iter().find(|record| record.name == name)?;
                Some(named).filter(allowed).or_else(|| {
                    records
                        .iter()
                        .filter(allowed)
                        .min_by_key(|record| record.enrolled_ms)
                })
            }
            None => records
                .iter()
                .filter(allowed)
                .min_by_key(|record| record.enrolled_ms),
        }?;
        Some(MasterWorker {
            id: chosen.id.clone(),
            name: chosen.name.clone(),
        })
    }
}

/// Whether `rules` let `record`'s host run its Master's harness: judged
/// on the host's name, OS, and tags, and the logins its link said that
/// harness takes there (a worker that said none, by rules naming no login).
fn allows(
    rules: &[vendetta_base::settings::placement::Rule],
    record: &super::registry::Record,
) -> bool {
    use vendetta_base::placement::{Choices, Origin, Place, Rules};
    use vendetta_base::settings::placement::{Kind, Os};
    let Some(harness) = &record.master_harness else {
        return true;
    };
    let place = Place {
        name: record.name.clone(),
        worker: record.name.clone(),
        os: Os::parse(&record.os).unwrap_or(Os::Linux),
        tags: record.tags.clone(),
        kind: Kind::Host,
    };
    let rules = Rules {
        rules,
        origin: Origin::Coordinator,
    };
    let choices = record
        .master_logins
        .as_ref()
        .map_or_else(Choices::default, choices);
    vendetta_base::placement::verdict(rules, &place, harness, &choices)
        .denied
        .is_none()
}

fn choices(
    logins: &vendetta_protocol::rpc::coordinator::MasterLogins,
) -> vendetta_base::placement::Choices {
    use vendetta_base::logins::Login;
    use vendetta_protocol::rpc::ui::{AgentLogin, LoginSource};
    let pair = |login: &AgentLogin| {
        let source = match login.source {
            LoginSource::Own => Login::Own,
            LoginSource::Coordinator => Login::Coordinator,
        };
        (login.provider, source)
    };
    vendetta_base::placement::Choices {
        defaults: vendetta_base::placement::Start {
            logins: logins.defaults.iter().map(pair).collect(),
            pick: logins.pick,
        },
        offered: logins.offered.iter().map(pair).collect(),
    }
}

/// How often the coordinator rereads `master_worker`.
pub fn every() -> Duration {
    vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_read_between_its_truncation_and_its_write_changes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("coordinator.toml");
        std::fs::write(&path, "[coordinator]\nmaster_worker = \"b\"\n").unwrap();
        let master = Master::new(path.clone(), None);
        master.refresh();
        assert_eq!(master.configured().as_deref(), Some("b"));
        std::fs::write(&path, "").unwrap();
        master.refresh();
        assert_eq!(master.configured().as_deref(), Some("b"));
        std::fs::write(&path, "[coordinator]\n").unwrap();
        master.refresh();
        assert_eq!(master.configured(), None);
    }

    #[test]
    fn a_worker_whose_rules_deny_its_masters_harness_is_skipped() {
        let rules: Vec<vendetta_base::settings::placement::Rule> = toml::from_str::<toml::Table>(
            "[[placement]]\ndeny = \"claude\"\non = { os = \"macos\" }\n",
        )
        .unwrap()["placement"]
            .clone()
            .try_into()
            .unwrap();
        let record = |os: &str, harness: Option<&str>| super::super::registry::Record {
            name: "mac".into(),
            os: os.into(),
            master_harness: harness.map(Into::into),
            ..Default::default()
        };
        assert!(!allows(&rules, &record("macos", Some("claude"))));
        assert!(allows(&rules, &record("linux", Some("claude"))));
        assert!(allows(&rules, &record("macos", Some("omp"))));
        assert!(allows(&rules, &record("macos", None)));
    }

    #[test]
    fn a_masters_login_is_judged_with_the_logins_its_worker_said() {
        use vendetta_protocol::LoginProvider;
        use vendetta_protocol::rpc::coordinator::MasterLogins;
        use vendetta_protocol::rpc::ui::{AgentLogin, LoginSource};
        let rules: Vec<vendetta_base::settings::placement::Rule> = toml::from_str::<toml::Table>(
            "[[placement]]\ndeny = \"claude\"\non = { os = \"macos\" }\nlogin = { claude = \"own\" }\n",
        )
        .unwrap()["placement"]
            .clone()
            .try_into()
            .unwrap();
        let login = |source| AgentLogin {
            provider: LoginProvider::Claude,
            source,
        };
        let record = |offered: Vec<AgentLogin>| super::super::registry::Record {
            name: "mac".into(),
            os: "macos".into(),
            master_harness: Some("claude".into()),
            master_logins: Some(MasterLogins {
                defaults: vec![login(LoginSource::Own)],
                pick: Some(LoginProvider::Claude),
                offered,
            }),
            ..Default::default()
        };
        assert!(!allows(&rules, &record(vec![login(LoginSource::Own)])));
        assert!(allows(
            &rules,
            &record(vec![
                login(LoginSource::Own),
                login(LoginSource::Coordinator)
            ])
        ));
    }
}
