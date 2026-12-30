//! The worker of the coordinator's own computer (docs/coordinator.md): joined, and its services
//! started, as soon as `coordinator.toml` names a plugin that runs on it or lets agents run here.
//! The user's service manager keeps it running from then on, never this process.
//!
//! Whether its services are to be started is judged by whether they are enabled: a deploy
//! stops a worker while the coordinator is still up, and it must stay stopped.

use super::{local_worker, registry::Registry, serve::Coordinator, serve::stopping};
use anyhow::{Result, bail, ensure};
use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::coordinator::{Join, Joined};

/// Has this computer's worker join: the worker's side (`worker::coordinator::join_own`), which
/// is told the URL to link at and what enrolls it.
pub type JoinOwn = Box<dyn Fn(&str, &dyn Fn(Join) -> Result<Joined>) -> Result<()> + Send>;

/// The worker on this computer, as its files say.
#[derive(Debug, PartialEq)]
enum Here {
    /// Joined to this coordinator.
    Joined,
    /// Joined to none, or to this one no more.
    Free,
    /// Joined to another coordinator, at this URL if its config names one.
    Elsewhere(Option<String>),
}

/// The worker whose config is at `config`, for the coordinator of `registry` that listens at
/// `url` and is reached at `public_url`.
fn here(registry: &Registry, config: &Path, url: &str, public_url: Option<&str>) -> Here {
    let dials = super::client::settings(config).map(|settings| settings.url);
    let enrolled = vendetta_base::enrollment::enrollment();
    let known = |id: &str| registry.name(id).is_some() || registry.former(id).is_some();
    let ours = |dialed: &str| {
        let dialed = dialed.trim_end_matches('/');
        dialed == url || public_url.is_some_and(|url| url.trim_end_matches('/') == dialed)
    };
    match (enrolled, dials) {
        // Cut short before its config named the URL, it links nowhere yet.
        (Some(_), Some(_)) if local_worker(registry).is_some() => Here::Joined,
        (Some(enrolled), _) if known(&enrolled.worker_id) => Here::Free,
        (_, Some(dialed)) if ours(&dialed) => Here::Free,
        (None, None) => Here::Free,
        (_, dialed) => Here::Elsewhere(dialed),
    }
}

/// Between two looks, and after the first failure.
fn every() -> Duration {
    vendetta_protocol::timer("OWN_WORKER", Duration::from_secs(2))
}

/// The longest pause after failures.
const PAUSE: Duration = Duration::from_secs(60);

/// Watches over it from a thread of its own until the coordinator stops: a service manager may
/// take its time. `url` is where this coordinator listens.
pub(super) fn start(coordinator: Arc<Coordinator>, url: String, join: JoinOwn) -> Result<()> {
    vendetta_instance::Builder::new()
        .name("coordinator own worker".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol_rt::Heartbeat::new(
                "Coordinator own worker",
                Duration::from_secs(900),
            );
            let (mut said, mut failures) = (String::new(), 0);
            let mut served = false;
            while stopping().is_none() {
                heartbeat.beat();
                let why = match look(&coordinator, &url, &join, &mut served) {
                    Ok(()) => {
                        failures = 0;
                        String::new()
                    }
                    Err(error) => {
                        failures += 1;
                        format!("{error:#}")
                    }
                };
                // Once per reason, not once a try.
                if !why.is_empty() && why != said {
                    eprintln!("Coordinator: this computer's worker: {why}");
                }
                said = why;
                let until = Instant::now() + pause(every(), failures);
                while stopping().is_none() && Instant::now() < until {
                    thread::sleep(super::serve::STOP_CHECK.min(every()));
                }
            }
        })?;
    Ok(())
}

/// How long to wait after so many `failures` in a row.
fn pause(every: Duration, failures: u32) -> Duration {
    let grown = every.saturating_mul(1 << failures.saturating_sub(1).min(10));
    grown.min(PAUSE.max(every))
}

/// One look: what is missing is made. `served` is whether its services were seen to since this
/// coordinator started, or it last joined.
fn look(coordinator: &Coordinator, url: &str, join: &JoinOwn, served: &mut bool) -> Result<()> {
    let registry = &coordinator.registry;
    if !coordinator.settings.needs_worker(registry) {
        *served = false;
        return Ok(());
    }
    let config = super::client::config_file(None)?;
    let public_url = coordinator.settings.public_url();
    match here(registry, &config, url, public_url.as_deref()) {
        Here::Joined => {}
        Here::Free => {
            *served = false;
            join(url, &|asked| {
                let joined = super::enroll::enroll_own(registry, asked)?;
                coordinator.credentials.workers_changed();
                Ok(joined)
            })?;
            eprintln!("Coordinator: this computer's worker joined");
        }
        Here::Elsewhere(at) => {
            let at = at.map(|url| format!(" ({url})")).unwrap_or_default();
            bail!(
                "it is joined to another coordinator{at}, so it doesn't run coordinator.toml's plugins; `vendetta coordinator leave` there lets it join this one"
            );
        }
    }
    if !*served {
        serve_worker()?;
        *served = true;
    }
    Ok(())
}

/// Enables and starts the worker's services, unless they are enabled or it runs without them.
fn serve_worker() -> Result<()> {
    let runs = || vendetta_protocol_rt::worker("coordinator-own-worker").is_ok();
    let enabled = crate::service::worker_enabled()?;
    if enabled == Some(true) || runs() {
        return Ok(());
    }
    ensure!(
        enabled.is_some(),
        "no user service manager here: start it with `vendetta notify start`"
    );
    for started in crate::service::start_worker()? {
        eprintln!("Coordinator: {started}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::enrollment::{Enrollment, directory};

    #[test]
    fn a_failure_waits_longer_each_time_and_a_minute_at_most() {
        let every = Duration::from_secs(2);
        let seconds = |failures| pause(every, failures).as_secs();
        assert_eq!([0, 1, 2, 3, 6, 99].map(seconds), [2, 2, 4, 8, 60, 60]);
    }

    #[test]
    fn a_worker_of_another_coordinator_is_told_from_one_that_may_join() {
        let folder = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("own-worker");
        instance.set_var("XDG_STATE_HOME", folder.path());
        instance.run(|| {
            let registry = Registry::open(
                folder.path().join("workers.json"),
                vendetta_protocol::BuildInfo::default(),
                Box::new(|_| ()),
            )
            .unwrap();
            let config = folder.path().join("config.toml");
            let own = "http://127.0.0.1:8760";
            let look = || here(&registry, &config, own, Some("https://fleet.example/"));
            let dials = |url: &str| {
                std::fs::write(&config, format!("[coordinator]\nurl = \"{url}\"\n")).unwrap();
            };
            let enrolled = |worker_id: &str, token: &str| {
                let kept = Enrollment {
                    worker_id: worker_id.into(),
                    token: token.into(),
                };
                let path = directory().join("enrollment.json");
                vendetta_protocol_rt::write_private(&path, &serde_json::to_vec(&kept).unwrap())
                    .unwrap();
            };
            assert_eq!(look(), Here::Free, "no worker yet");
            dials("https://fleet.example");
            assert_eq!(
                look(),
                Here::Free,
                "this one's address, its enrollment lost"
            );
            dials("https://other.example");
            let elsewhere = || Here::Elsewhere(Some("https://other.example".into()));
            assert_eq!(look(), elsewhere());
            enrolled("ffffffffffffffff", "theirs");
            assert_eq!(look(), elsewhere());
            std::fs::remove_file(&config).unwrap();
            assert_eq!(look(), Here::Elsewhere(None));

            let key = |byte: u8| {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.encode([byte; 32])
            };
            let asked = Join {
                name: "hub".into(),
                identity_pub: key(1),
                seal_pub: key(2),
                ..Join::default()
            };
            let joined = super::super::enroll::enroll_own(&registry, asked).unwrap();
            enrolled(&joined.worker_id, &joined.token);
            assert_eq!(
                look(),
                Here::Free,
                "cut short before its config was written"
            );
            dials(own);
            assert_eq!(look(), Here::Joined);
            registry.remove(&joined.worker_id, true).unwrap();
            assert_eq!(look(), Here::Free, "removed, and brought back");
        });
    }
}
