//! Synced credentials on the coordinator (docs/dev/coordinator-credentials.md, "Sealed
//! credentials"): `credentials/NAME.json`, each a [`Sealed`] record a worker
//! pushed. The coordinator reads only names, versions, and which workers
//! hold a key; it has no data key and no private key, and nothing it keeps
//! opens a value. A worker's push is refused unless it is the next version,
//! names enrolled workers only, and, under its [`lease_of`], carries the
//! epoch it holds.

use super::now_ms;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use vendetta_secrets::sealed::{Kept, Sealed, valid_name};

/// The lease that guards `name`'s value: a plugin's job for `plugin.NAME`,
/// `refresh:NAME` for any other.
pub fn lease_of(name: &str) -> String {
    name.strip_prefix("plugin.")
        .map_or_else(|| format!("refresh:{name}"), ToOwned::to_owned)
}

/// Whether `next` is `current`'s value for every worker that holds it, and
/// perhaps more: what the owner's approval pushes.
fn approval(current: &Sealed, next: &Sealed) -> bool {
    current.data == next.data && current.keys.keys().all(|id| next.keys.contains_key(id))
}

/// The most credentials one coordinator keeps.
const MAX_CREDENTIALS: usize = 128;
pub struct Credentials {
    records: Kept,
    /// Held while a record is read and replaced.
    lock: Mutex<()>,
    /// Rises with each change, so links tell their workers.
    version: AtomicU64,
}

/// A worker's push: the next version, and the lease it holds when the
/// credential's refresh is leased.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Put {
    credential: Sealed,
    #[serde(default)]
    lease: Option<Fence>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    job: String,
    epoch: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

impl Credentials {
    pub fn open(dir: PathBuf) -> Result<Self> {
        vendetta_protocol_rt::private_state_directory(&dir)?;
        Ok(Self {
            records: Kept::new(dir),
            lock: Mutex::default(),
            version: AtomicU64::new(1),
        })
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn changed(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    /// Workers came or went: every link is told the versions again, so
    /// each worker's page shows who waits.
    pub(crate) fn workers_changed(&self) {
        self.changed();
    }

    pub fn get(&self, name: &str) -> Result<Option<Sealed>> {
        self.records.get(name)
    }

    pub fn all(&self) -> Vec<Sealed> {
        self.records.all()
    }

    fn save(&self, sealed: &Sealed) -> Result<()> {
        self.records.put(sealed)
    }

    /// Worker `from`'s push of `sealed`. `enrolled` is every enrolled worker's id.
    fn put(
        &self,
        from: &str,
        sealed: Sealed,
        enrolled: &[String],
        fence: impl FnOnce() -> Result<()>,
    ) -> Result<u64> {
        ensure!(
            valid_name(&sealed.name),
            "Not a credential name: {:?}",
            sealed.name
        );
        ensure!(
            sealed.keys.contains_key(from),
            "A worker pushes only a credential it holds"
        );
        for id in sealed.keys.keys() {
            ensure!(
                enrolled.contains(id),
                "Worker {id} is not enrolled: a credential is sealed to enrolled workers only"
            );
        }
        let _lock = self.lock.lock().unwrap();
        let current = self.get(&sealed.name)?;
        if current.is_none() {
            ensure!(
                self.all().len() < MAX_CREDENTIALS,
                "This coordinator keeps {MAX_CREDENTIALS} credentials"
            );
        }
        let next = current.as_ref().map_or(1, |current| current.version + 1);
        ensure!(
            sealed.version == next,
            "credential_conflict: {} is at version {}; push version {next}",
            sealed.name,
            next - 1
        );
        // Under its refresh lease, only the holder at its epoch writes.
        fence()?;
        self.save(&sealed)?;
        self.changed();
        Ok(sealed.version)
    }

    /// Worker `id` was removed: its keys go from every record. What it
    /// opened already is not rotated.
    pub(crate) fn drop_worker(&self, id: &str) -> Result<()> {
        let _lock = self.lock.lock().unwrap();
        let mut any = false;
        for mut sealed in self.all() {
            if sealed.keys.remove(id).is_some() {
                self.save(&sealed)?;
                any = true;
            }
        }
        if any {
            self.changed();
        }
        Ok(())
    }

    /// Every credential's name and version, for the links to tell.
    pub fn versions(&self) -> Vec<(String, u64)> {
        self.all()
            .into_iter()
            .map(|sealed| (sealed.name, sealed.version))
            .collect()
    }

    pub(super) fn forget(&self, name: &str) -> Result<bool> {
        let _lock = self.lock.lock().unwrap();
        let removed = self.records.remove(name)?;
        if removed {
            self.changed();
        }
        Ok(removed)
    }
}

/// The credential calls a worker makes on a channel it opened.
pub fn serve(
    coordinator: &super::serve::Coordinator,
    from: &str,
    method: &str,
    params: Value,
) -> Result<Option<Value>> {
    let credentials = &coordinator.credentials;
    let answer = match method {
        "credential_put" => {
            let put: Put = serde_json::from_value(params)?;
            let name = put.credential.name.clone();
            let enrolled: Vec<String> = coordinator
                .registry
                .list()
                .into_iter()
                .map(|worker| worker.id)
                .collect();
            // A worker on a host another made is never sealed one: an
            // approval re-wrapping its key is refused.
            for holder in put.credential.keys.keys() {
                coordinator
                    .registry
                    .refuse_provisioned(holder, "gets no synced credential")?;
            }
            let job = lease_of(&name);
            let plugins = name.starts_with("plugin.");
            let approves = plugins
                && credentials
                    .get(&name)?
                    .is_some_and(|current| approval(&current, &put.credential));
            let version = credentials.put(from, put.credential, &enrolled, || {
                match &put.lease {
                    Some(fence) => {
                        ensure!(
                            fence.job == job,
                            "A push of {name} is fenced by {job}, not {}",
                            fence.job
                        );
                        coordinator.leases.fence(&job, from, fence.epoch)
                    }
                    None if approves => Ok(()),
                    // A plugin's secret no record has yet is taken from whoever
                    // has it; after that only its holder writes.
                    None if plugins => {
                        ensure!(
                            !coordinator.plugin_state.recorded(&job),
                            "{}: only the holder of {job} pushes {name}",
                            vendetta_protocol::rpc::coordinator::LEASE_STALE
                        );
                        Ok(())
                    }
                    // Once refreshed under a lease, every push carries its epoch.
                    None if coordinator
                        .leases
                        .all()
                        .iter()
                        .any(|grant| grant.job == job) =>
                    {
                        bail!(
                            "{}: {job} is leased; push with its epoch",
                            vendetta_protocol::rpc::coordinator::LEASE_STALE
                        )
                    }
                    None => Ok(()),
                }
            })?;
            json!({"name": name, "version": version, "at_ms": now_ms()})
        }
        "credential_get" => {
            let named: Named = serde_json::from_value(params)?;
            let sealed = credentials
                .get(&named.name)?
                .with_context(|| format!("No credential {} is synced", named.name))?;
            serde_json::to_value(sealed)?
        }
        "credential_list" => {
            let enrolled = coordinator.registry.seal_keys();
            let list: Vec<Value> = credentials
                .all()
                .into_iter()
                .map(|sealed| {
                    let waiting: Vec<&(String, String, String)> = enrolled
                        .iter()
                        .filter(|(id, _, _)| !sealed.keys.contains_key(id))
                        .collect();
                    let pending: Vec<&str> = waiting.iter().map(|(id, _, _)| id.as_str()).collect();
                    let names: Vec<Value> = waiting
                        .iter()
                        .map(|(id, name, _)| json!({"id": id, "name": name}))
                        .collect();
                    json!({"name": sealed.name, "version": sealed.version,
                        "holders": sealed.keys.keys().collect::<Vec<_>>(), "pending": pending,
                        "pending_workers": names})
                })
                .collect();
            json!({"credentials": list})
        }
        // Each enrolled worker and its public sealing key, to seal to.
        "credential_recipients" => {
            let recipients: Vec<Value> = coordinator
                .registry
                .seal_keys()
                .into_iter()
                .map(|(id, name, seal_pub)| json!({"id": id, "name": name, "seal_pub": seal_pub}))
                .collect();
            json!({"workers": recipients})
        }
        "credential_forget" => {
            let named: Named = serde_json::from_value(params)?;
            json!({"forgotten": credentials.forget(&named.name)?})
        }
        _ => return Ok(None),
    };
    Ok(Some(answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_secrets::sealed::public_of;

    fn record(name: &str, version: u64, holders: &[&str]) -> Sealed {
        let recipients: Vec<(String, [u8; 32])> = holders
            .iter()
            .map(|id| ((*id).to_owned(), public_of(&[id.len() as u8 + 1; 32])))
            .collect();
        Sealed::new(name, version, b"fixture-value", &recipients).unwrap()
    }

    #[test]
    fn pushes_are_the_next_version_of_enrolled_holders_and_never_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let store = Credentials::open(dir.path().join("credentials")).unwrap();
        let enrolled = vec!["a".to_owned(), "bb".to_owned()];
        let ok = || Ok(());
        assert_eq!(
            store
                .put("a", record("claude", 1, &["a", "bb"]), &enrolled, ok)
                .unwrap(),
            1
        );
        assert!(
            store
                .put("a", record("claude", 1, &["a"]), &enrolled, ok)
                .is_err(),
            "not the next"
        );
        assert!(
            store
                .put("a", record("claude", 3, &["a"]), &enrolled, ok)
                .is_err(),
            "skips one"
        );
        assert!(
            store
                .put("ccc", record("claude", 2, &["ccc"]), &enrolled, ok)
                .is_err(),
            "not enrolled"
        );
        assert!(
            store
                .put("bb", record("claude", 2, &["a"]), &enrolled, ok)
                .is_err(),
            "not a holder"
        );
        let stale = || bail!("lease_stale: no");
        assert!(
            store
                .put("a", record("claude", 2, &["a"]), &enrolled, stale)
                .is_err()
        );
        assert_eq!(
            store.get("claude").unwrap().unwrap().version,
            1,
            "a refused push changes nothing"
        );
        store
            .put("a", record("claude", 2, &["a", "bb"]), &enrolled, ok)
            .unwrap();
        store.drop_worker("bb").unwrap();
        assert_eq!(
            store
                .get("claude")
                .unwrap()
                .unwrap()
                .keys
                .keys()
                .collect::<Vec<_>>(),
            ["a"]
        );
        for entry in std::fs::read_dir(dir.path().join("credentials")).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("fixture-value"));
        }
        assert!(store.get("../x").is_err());
    }

    #[test]
    fn only_every_holder_kept_and_the_same_value_is_an_approval() {
        let current = record("plugin.github", 1, &["a", "bb"]);
        let mut more = current.clone();
        more.keys.insert("ccc".into(), more.keys["a"].clone());
        assert!(approval(&current, &more));
        let mut fewer = more.clone();
        fewer.keys.remove("bb");
        assert!(!approval(&current, &fewer));
        assert!(!approval(
            &current,
            &record("plugin.github", 2, &["a", "bb"])
        ));
    }
}
