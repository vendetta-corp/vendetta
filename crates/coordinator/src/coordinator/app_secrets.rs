//! What `[app]` of `coordinator.toml` reads: its `{ secret }` references. One
//! is read once the owner confirmed it on the Master's worker, which is
//! remembered. A `local://` one is read here from the coordinator's own store,
//! with no plugin and no worker up; any other scheme by that worker.

use super::{plugins, serve::Coordinator};
use anyhow::Result;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Mutex,
    time::Duration,
};
use vendetta_protocol::secrets::{
    self as wire, ConfigReference, ErrorCode, SecretRef, SecretValue,
};
use vendetta_secrets::coded;

/// The scheme of the coordinator's own store.
const LOCAL: &str = "local";

/// Which references the owner confirmed on the Master's worker: hashes, never values.
pub struct State {
    confirmed_file: PathBuf,
    /// Hashes of each plugin, reference, command and the places naming it ([`hash`]): confirmed on the Master's worker once,
    /// kept so a restart with no worker linked still reads a `local://` reference.
    confirmed: Mutex<BTreeSet<String>>,
}

/// What a confirmation is kept as: the plugin, the reference, the command the
/// plugin runs and every place that names it (`references/OWNER` or a
/// `coordinator.toml` key), so another command or owner asks the owner again.
fn hash(
    all: &[ConfigReference],
    commands: &BTreeMap<String, Vec<String>>,
    plugin: &str,
    reference: &SecretRef,
) -> String {
    let name = format!("{}{plugin}", vendetta_secrets::COORDINATOR_PLUGIN);
    let command = commands.get(&name).cloned().unwrap_or_default();
    let paths: BTreeSet<&Vec<String>> = all
        .iter()
        .filter(|found| found.plugin == name && found.reference == *reference)
        .map(|found| &found.path)
        .collect();
    let named = serde_json::to_string(&(command, paths)).unwrap_or_default();
    let digest = Sha256::digest(format!("{plugin}\0{reference}\0{named}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl State {
    pub fn open(dir: &std::path::Path) -> Result<Self> {
        let confirmed_file = dir.join("secrets-confirmed.json");
        let confirmed = std::fs::read(&confirmed_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Ok(Self {
            confirmed: Mutex::new(confirmed),
            confirmed_file,
        })
    }

    /// Remembers a confirmation's hash ([`hash`]), on disk too, in `confirmed`,
    /// this state's own set its caller holds.
    fn remember(&self, confirmed: &mut BTreeSet<String>, known: String) -> Result<()> {
        debug_assert!(
            known.len() == 64 && known.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "only a hash is kept"
        );
        confirmed.insert(known);
        vendetta_protocol_rt::write_private(
            &self.confirmed_file,
            &serde_json::to_vec(&*confirmed)?,
        )?;
        Ok(())
    }

    /// Forgets every confirmation `all` no longer names as it was confirmed.
    fn prune(
        &self,
        all: &[ConfigReference],
        commands: &BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        let allowed: BTreeSet<String> = all
            .iter()
            .filter_map(|found| {
                let plugin = found
                    .plugin
                    .strip_prefix(vendetta_secrets::COORDINATOR_PLUGIN)?;
                Some(hash(all, commands, plugin, &found.reference))
            })
            .collect();
        let mut confirmed = self.confirmed.lock().unwrap();
        let before = confirmed.len();
        confirmed.retain(|known| allowed.contains(known));
        if confirmed.len() != before {
            vendetta_protocol_rt::write_private(
                &self.confirmed_file,
                &serde_json::to_vec(&*confirmed)?,
            )?;
        }
        Ok(())
    }
}

/// Every reference `coordinator.toml` names, for the worker that confirms them.
pub(super) fn all_references(coordinator: &Coordinator) -> Vec<ConfigReference> {
    let mut all = coordinator.references.clone();
    // What `tools` declared (`tools_secrets.rs`).
    all.extend(coordinator.tools_secrets.references(&coordinator.commands));
    all
}

/// What was confirmed for references no longer named as they were is
/// forgotten, so naming one again asks the owner again.
pub(super) fn settle(coordinator: &Coordinator) -> Result<()> {
    coordinator
        .app_secrets
        .prune(&all_references(coordinator), &coordinator.commands)
}

fn key(coordinator: &Coordinator, plugin: &str, reference: &SecretRef) -> String {
    hash(
        &all_references(coordinator),
        &coordinator.commands,
        plugin,
        reference,
    )
}

pub(super) fn config_names(coordinator: &Coordinator, plugin: &str, reference: &SecretRef) -> bool {
    let name = format!("{}{plugin}", vendetta_secrets::COORDINATOR_PLUGIN);
    coordinator
        .references
        .iter()
        .any(|found| found.plugin == name && found.reference == *reference)
}

/// A reference `plugin` declared or its table names: a `local://` one read
/// here once the owner confirmed it, else by the Master's worker.
pub(super) fn read(
    coordinator: &Coordinator,
    plugin: &str,
    reference: &SecretRef,
    wait: Duration,
) -> Result<SecretValue> {
    // `local://` is the coordinator's own: the Master's worker's is another vault.
    if reference.scheme() != LOCAL {
        let answer = plugins::secret_config(
            coordinator,
            plugin,
            json!({"reference": reference, "wait_ms": wait.as_millis() as u64}),
        )?;
        return serde_json::from_value::<wire::ConfigSecretAnswer>(answer)
            .map(|answer| answer.value)
            .map_err(|_| coded(ErrorCode::Failed, "the worker answered wrongly"));
    }
    confirmed(coordinator, plugin, reference)?;
    let store = plugins::state_home().join("vendetta/local-secrets");
    vendetta_local_secrets::read(&store, reference).map_err(|fault| coded(fault.code, fault.words))
}

/// Whether the owner confirmed `reference` for `plugin`: remembered, else asked
/// of the Master's worker once and remembered. `secrets_pending` until then.
fn confirmed(coordinator: &Coordinator, plugin: &str, reference: &SecretRef) -> Result<()> {
    let state = &coordinator.app_secrets;
    let known = key(coordinator, plugin, reference);
    if state.confirmed.lock().unwrap().contains(&known) {
        return Ok(());
    }
    let answer = plugins::worker_call(
        coordinator,
        plugin,
        wire::SECRET_CONFIRMED,
        serde_json::to_value(wire::SecretConfirmedArgs {
            reference: reference.clone(),
        })?,
        Duration::from_secs(15),
    )
    .map_err(|error| {
        coded(
            ErrorCode::Failed,
            &format!("the owner's confirmation could not be checked: {error:#}"),
        )
    })?;
    let answer: wire::SecretConfirmedAnswer = serde_json::from_value(answer)
        .map_err(|_| coded(ErrorCode::Failed, "the worker answered wrongly"))?;
    if !answer.confirmed {
        return Err(coded(
            ErrorCode::Pending,
            "confirm the secret references with `vendetta secret confirm`",
        ));
    }
    let mut confirmed = state.confirmed.lock().unwrap();
    // The plugin may have declared otherwise while the worker answered: what
    // the owner confirmed is kept only as it still stands.
    if key(coordinator, plugin, reference) != known {
        return Err(coded(
            ErrorCode::Pending,
            "the plugin's references changed while the owner's confirmation was checked; ask again",
        ));
    }
    state.remember(&mut confirmed, known)
}

/// A `secret_config` for a `local://` reference, answered here: `None` for any
/// other scheme, which the Master's worker reads.
pub(super) fn config(
    coordinator: &Coordinator,
    plugin: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let args: wire::ConfigSecretArgs = serde_json::from_value(params.clone()).ok()?;
    (args.reference.scheme() == LOCAL).then(|| {
        if !config_names(coordinator, plugin, &args.reference) {
            return Err(coded(
                ErrorCode::NotFound,
                &format!("coordinator.toml names no such secret for {plugin}"),
            ));
        }
        let wait = args
            .wait_ms
            .map_or(Duration::from_secs(30), Duration::from_millis);
        read(coordinator, plugin, &args.reference, wait).map(|value| json!({"value": value}))
    })
}

#[cfg(test)]
mod tests {
    use super::{super::tools_secrets, *};
    use vendetta_protocol::secrets::PluginReference;

    /// A confirmation is kept only while the references stand as confirmed:
    /// another owner, command or a dropped reference forgets it, at start too.
    #[test]
    fn a_confirmation_is_forgotten_once_its_reference_is_named_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path()).unwrap();
        let declared = tools_secrets::State::open(dir.path()).unwrap();
        let reference = SecretRef::parse("local://MCP/brave").unwrap();
        let declare = |owner: &str| {
            declared.declared.lock().unwrap().insert(
                "tools".into(),
                vec![PluginReference {
                    reference: reference.clone(),
                    owner: owner.into(),
                }],
            );
        };
        let commands: BTreeMap<String, Vec<String>> = [(
            "coordinator-tools".to_owned(),
            vec!["/opt/tools".to_owned()],
        )]
        .into();
        declare("mcp:brave");
        let all = declared.references(&commands);
        let first = hash(&all, &commands, "tools", &reference);
        state.confirmed.lock().unwrap().insert(first.clone());
        state.prune(&all, &commands).unwrap();
        assert!(state.confirmed.lock().unwrap().contains(&first));

        let other: BTreeMap<String, Vec<String>> = [(
            "coordinator-tools".to_owned(),
            vec!["/tmp/tools".to_owned()],
        )]
        .into();
        assert_ne!(
            first,
            hash(&declared.references(&other), &other, "tools", &reference)
        );

        declare("mcp:other");
        let all = declared.references(&commands);
        assert_ne!(first, hash(&all, &commands, "tools", &reference));
        state.prune(&all, &commands).unwrap();
        assert!(state.confirmed.lock().unwrap().is_empty());

        // What a restart loads is pruned against what is named now.
        state.confirmed.lock().unwrap().insert(first.clone());
        vendetta_protocol_rt::write_private(
            &state.confirmed_file,
            &serde_json::to_vec(&*state.confirmed.lock().unwrap()).unwrap(),
        )
        .unwrap();
        let again = State::open(dir.path()).unwrap();
        again
            .prune(&declared.references(&commands), &commands)
            .unwrap();
        assert!(again.confirmed.lock().unwrap().is_empty());
        assert!(
            !String::from_utf8(std::fs::read(&again.confirmed_file).unwrap())
                .unwrap()
                .contains(&first)
        );
    }

    /// What the owner confirmed outlives a restart with no worker up, and the
    /// file keeps its hash alone, never the reference or its value.
    #[test]
    fn a_confirmation_outlives_a_restart_as_a_hash() {
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path()).unwrap();
        let declared = tools_secrets::State::open(dir.path()).unwrap();
        let reference = SecretRef::parse("local://MCP/brave").unwrap();
        let list = vec![PluginReference {
            reference: reference.clone(),
            owner: "mcp:brave".into(),
        }];
        assert!(declared.set_declared("tools", list.clone()).unwrap());
        assert!(!declared.set_declared("tools", list).unwrap());
        let commands: BTreeMap<String, Vec<String>> = [(
            "coordinator-tools".to_owned(),
            vec!["/opt/tools".to_owned()],
        )]
        .into();
        let known = hash(
            &declared.references(&commands),
            &commands,
            "tools",
            &reference,
        );
        state
            .remember(&mut state.confirmed.lock().unwrap(), known.clone())
            .unwrap();
        drop((state, declared));
        let declared = tools_secrets::State::open(dir.path()).unwrap();

        let again = State::open(dir.path()).unwrap();
        again
            .prune(&declared.references(&commands), &commands)
            .unwrap();
        // The key a lookup makes from what the restarted state declares.
        let key = hash(
            &declared.references(&commands),
            &commands,
            "tools",
            &reference,
        );
        assert!(again.confirmed.lock().unwrap().contains(&key));
        let file = std::fs::read_to_string(&again.confirmed_file).unwrap();
        assert!(!file.contains("MCP") && !file.contains("brave"), "{file}");
        let kept: Vec<String> = serde_json::from_str(&file).unwrap();
        assert_eq!(kept, vec![known]);
        assert!(
            kept.iter()
                .all(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())),
            "{kept:?}"
        );
    }
}
