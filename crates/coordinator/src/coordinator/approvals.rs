//! Whether the coordinator's app shows approval cards: once `[app]` turned
//! them off (`secret_approvals = false`) they stay off, whatever
//! `coordinator.toml` says next, until the owner confirmed on a worker that it
//! shows them again. The worker that answers the app's rest asks the owner,
//! as it does for its own config, and the coordinator remembers what is off.

use super::{link::Link, plugins, serve::Coordinator};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_protocol::secrets as wire;

/// The calls that show approval cards, answer one, or list and end what one gave.
const CARDS: &[&str] = &[
    wire::SECRET_REQUESTS,
    wire::SECRET_DECIDE,
    wire::SECRET_GRANTS,
    wire::SECRET_REVOKE,
    wire::SECRET_POLICY_CONFIRM,
];

/// How long a worker has to answer.
const ANSWER: Duration = Duration::from_secs(15);

pub struct Approvals {
    file: PathBuf,
    /// Off in `coordinator.toml` as this coordinator started with it.
    set_off: bool,
    off: Mutex<Off>,
}

/// What is kept of the cards, on disk as each app once off with the id of that off.
#[derive(Clone)]
enum Off {
    /// The file can't be read: off.
    Unread,
    On,
    /// Off until the owner confirmed this off.
    Since(String),
}

/// The app as its off is confirmed by name.
const APP: &str = vendetta_plugins::APP;

impl Approvals {
    /// The state in `dir`, off from now on with `set_off`. An off is a new one
    /// at each start, so no earlier yes is one to it.
    pub fn open(dir: &Path, set_off: bool) -> Result<Self> {
        let file = dir.join("secret-approvals-off.json");
        let kept: Option<BTreeMap<String, String>> = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(BTreeMap::new()),
            Err(_) => None,
        };
        let off = match kept {
            None => {
                eprintln!(
                    "Coordinator: {} can't be read, so its app shows no approval cards",
                    file.display()
                );
                Off::Unread
            }
            Some(_) if set_off => {
                let id = id()?;
                save(&file, Some(&id))?;
                Off::Since(id)
            }
            Some(mut kept) => kept.remove(APP).map_or(Off::On, Off::Since),
        };
        Ok(Self {
            file,
            set_off,
            off: Mutex::new(off),
        })
    }

    /// The off the owner has yet to confirm, the cards being on in
    /// `coordinator.toml` again.
    fn waiting(&self) -> BTreeMap<String, String> {
        match &*self.off.lock().unwrap() {
            Off::Since(id) if !self.set_off => [(APP.to_owned(), id.clone())].into(),
            _ => BTreeMap::new(),
        }
    }

    /// Whether they are off, in `coordinator.toml` or until the owner confirms.
    fn any_off(&self) -> bool {
        !matches!(*self.off.lock().unwrap(), Off::On)
    }

    /// Refuses the app's `method` while its cards are off. `ask` has a worker
    /// say whether the owner confirmed what waits.
    fn allow(
        &self,
        method: &str,
        ask: impl FnOnce(&BTreeMap<String, String>) -> Result<Vec<String>>,
    ) -> Result<()> {
        if method == wire::SECRET_APPROVALS_CONFIRMED {
            bail!("owner_only: the coordinator alone asks {method}");
        }
        if !CARDS.contains(&method) {
            return Ok(());
        }
        let refused = |why: &str| bail!("owner_only: {APP}'s secret approvals are off: {why}");
        match &*self.off.lock().unwrap() {
            Off::Unread => return refused("the coordinator can't read what it kept of them"),
            Off::On => return Ok(()),
            Off::Since(_) if self.set_off => return refused("in coordinator.toml"),
            Off::Since(_) => {}
        }
        // Not held while the worker answers; this coordinator adds none meanwhile.
        match ask(&self.waiting()) {
            Ok(confirmed) if confirmed.iter().any(|name| name == APP) => {}
            Ok(_) => return refused("confirm them with `vendetta secret confirm`"),
            // Not `owner_only`: the app asks again.
            Err(error) => {
                bail!("{APP}'s secret approvals: no worker could be asked: {error:#}")
            }
        }
        *self.off.lock().unwrap() = Off::On;
        // Kept unsaved, a restart asks the owner once more.
        if let Err(error) = save(&self.file, None) {
            eprintln!("Coordinator: {APP}'s cards are on, but not saved: {error:#}");
        }
        Ok(())
    }
}

fn save(file: &Path, id: Option<&str>) -> Result<()> {
    let off: BTreeMap<&str, &str> = id.map(|id| (APP, id)).into_iter().collect();
    vendetta_protocol_rt::write_private(file, &serde_json::to_vec(&off)?)
        .with_context(|| format!("Write {}", file.display()))
}

/// An id no other off has.
fn id() -> Result<String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| anyhow!("No random bytes"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Refuses the app's `method` while its cards are off, asking the worker its
/// rest goes to whether the owner confirmed them back on.
pub(super) fn allow(coordinator: &Coordinator, method: &str) -> Result<()> {
    coordinator.approvals.allow(method, |waiting| {
        let (worker, link) = plugins::pick(coordinator).context("none is linked")?;
        ask(&link, &worker, waiting)
    })
}

/// Has `worker` ask the owner about those `waiting`: which they confirmed.
fn ask(link: &Arc<Link>, worker: &str, waiting: &BTreeMap<String, String>) -> Result<Vec<String>> {
    // With no references: those are for the worker the rest goes to alone.
    let hello = json!({
        "plugin": format!("relay:{APP}"),
        "protocol": vendetta_protocol::PROTOCOL,
        "secrets": true,
    });
    let args = serde_json::to_value(wire::ApprovalsConfirmedArgs {
        off: waiting.clone(),
    })?;
    let method = wire::SECRET_APPROVALS_CONFIRMED;
    let answer = plugins::secret_call(link, worker, hello, method, args, ANSWER)?;
    Ok(serde_json::from_value::<wire::ApprovalsConfirmedAnswer>(answer)?.confirmed)
}

/// A worker linked: the one that answers the app's rest now hears what
/// waits, and every other that nothing does there. With none off, none is told.
pub(super) fn announce(coordinator: &Coordinator) {
    if !coordinator.approvals.any_off() {
        return;
    }
    let mut waiting = coordinator.approvals.waiting();
    let told: Vec<_> = (plugins::linked(coordinator).into_iter())
        .map(|(worker, link)| (worker, link, std::mem::take(&mut waiting)))
        .collect();
    let _ = vendetta_instance::Builder::new()
        .name("coord-approvals".into())
        .spawn(move || {
            for (worker, link, waiting) in told {
                // One that did not hear it does when the app next asks for cards.
                let _ = ask(&link, &worker, &waiting);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The coordinator started on `coordinator.toml`'s `[app]` of `toml`.
    fn started(dir: &Path, toml: &str) -> Approvals {
        let tables: toml::Table = toml.parse().unwrap();
        let off = vendetta_secrets::policy::coordinator_approvals_off(&tables);
        Approvals::open(dir, off.iter().any(|name| name == APP)).unwrap()
    }

    /// Whether the app reads the cards, a worker answering that `yes` are confirmed.
    fn shows(approvals: &Approvals, yes: &[&str]) -> bool {
        let yes = yes.iter().map(|name| (*name).to_owned()).collect();
        let allowed = approvals.allow(wire::SECRET_REQUESTS, |_| Ok(yes));
        let refused = |error: &anyhow::Error| format!("{error:#}").starts_with("owner_only: ");
        assert!(allowed.as_ref().err().is_none_or(refused), "{allowed:?}");
        allowed.is_ok()
    }

    const OFF: &str = "[app]\nsecret_approvals = false\n";

    #[test]
    fn cards_once_off_come_back_once_the_owner_confirms() {
        for on in ["[app]\n", "[app]\nsecret_approvals = true\n", ""] {
            let dir = tempfile::tempdir().unwrap();
            let never = started(dir.path(), "[app]\n");
            assert!(!never.any_off());
            let unasked = |_: &BTreeMap<String, String>| -> Result<Vec<String>> {
                panic!("a worker is asked nothing")
            };
            for method in CARDS {
                never.allow(method, unasked).unwrap();
            }
            // Off at once, whatever a worker says.
            let off = started(dir.path(), OFF);
            assert!(!shows(&off, &[APP]) && off.waiting().is_empty() && off.any_off());
            for method in CARDS {
                off.allow(method, unasked).unwrap_err();
            }
            off.allow(wire::SECRET_CONFIG, unasked).unwrap();

            let again = started(dir.path(), on);
            let id = again.waiting()[APP].clone();
            assert!(!shows(&again, &[]) && !shows(&again, &["other"]), "{on}");
            let away = |_: &BTreeMap<String, String>| bail!("worker_unreachable: away");
            let error = (again.allow(wire::SECRET_REQUESTS, away)).unwrap_err();
            assert!(!format!("{error:#}").starts_with("owner_only"), "{error:#}");
            (again.allow(wire::SECRET_APPROVALS_CONFIRMED, unasked)).unwrap_err();
            // The same off after a restart, until the owner's yes.
            let again = started(dir.path(), on);
            assert_eq!(again.waiting()[APP], id);
            assert!(shows(&again, &[APP]) && shows(&again, &[]), "{on}");
            let restarted = started(dir.path(), on);
            assert!(shows(&restarted, &[]), "{on}");
            assert!(restarted.waiting().is_empty());

            // Off anew: that yes is none to this.
            started(dir.path(), OFF);
            assert_ne!(started(dir.path(), on).waiting()[APP], id, "{on}");
        }
    }

    #[test]
    fn what_was_off_unread_every_card_stays_off() {
        let dir = tempfile::tempdir().unwrap();
        started(dir.path(), OFF);
        let file = dir.path().join("secret-approvals-off.json");
        std::fs::write(&file, "{").unwrap();
        let approvals = started(dir.path(), "[app]\n");
        assert!(!shows(&approvals, &[APP]));
        assert_eq!(std::fs::read(&file).unwrap(), b"{");
    }
}
