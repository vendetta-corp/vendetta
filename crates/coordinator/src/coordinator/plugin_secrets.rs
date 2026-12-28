//! Secrets on the coordinator: the
//! providers it runs from `coordinator.toml` (`local-secrets`), which it
//! serves as a worker serves its own (`secrets-SCHEME`, in the plugins'
//! services registry), and the plugin secrets its plugins call
//! (`plugin_secret_*`) through the one implementation a worker runs too
//! (`vendetta_secrets::plugin_api`). A `local://` reference is read here,
//! with no worker up, once the owner has confirmed it on the Master's
//! worker; any other scheme is read by that worker.

use super::{plugins, serve::Coordinator};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_people::secrets::providers;
use vendetta_protocol::rpc::coordinator::PLACES;
use vendetta_protocol::secrets::{
    self as wire, ConfigReference, DESCRIBE, DescribeArgs, Described, ErrorCode, PluginReference,
    REVEAL, RevealArgs, Revealed, SecretRef, SecretValue,
};
use vendetta_secrets::{
    coded,
    plugin_api::{self, Declared, Provide, Provider},
};

/// The plugins this coordinator runs as password managers.
pub const PROVIDERS: &[&str] = &["local-secrets"];

pub fn is_provider(plugin: &str) -> bool {
    PROVIDERS.contains(&plugin)
}

/// Whether `plugin` serves the coordinator itself ([`service`]).
pub fn serves(plugin: &str) -> bool {
    is_provider(plugin) || plugin == PLACES
}

/// What each coordinator plugin declared it reads, and which references the
/// owner confirmed on the Master's worker. Both are references, never values.
pub struct State {
    declared_file: PathBuf,
    confirmed_file: PathBuf,
    declared: Mutex<BTreeMap<String, Vec<PluginReference>>>,
    /// Hashes of each plugin, reference, command and the places naming it ([`hash`]): confirmed on the Master's worker once,
    /// kept so a restart with no worker linked still reads a `local://` reference.
    confirmed: Mutex<BTreeSet<String>>,
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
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
        let (declared_file, confirmed_file) = (
            dir.join("secrets-declared.json"),
            dir.join("secrets-confirmed.json"),
        );
        Ok(Self {
            declared: Mutex::new(load(&declared_file)),
            confirmed: Mutex::new(load(&confirmed_file)),
            declared_file,
            confirmed_file,
        })
    }

    /// What plugins declared, as references of the coordinator's plugins on
    /// the worker that confirms them (`coordinator-PLUGIN`, path
    /// `references/OWNER`), each bound to the command in `commands`.
    pub fn references(&self, commands: &BTreeMap<String, Vec<String>>) -> Vec<ConfigReference> {
        self.declared
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(plugin, references)| {
                let plugin = format!("{}{plugin}", vendetta_secrets::COORDINATOR_PLUGIN);
                let command = commands.get(&plugin).cloned().unwrap_or_default();
                references.iter().map(move |found| ConfigReference {
                    plugin: plugin.clone(),
                    path: vec![
                        vendetta_secrets::DECLARED_PATH.to_owned(),
                        found.owner.clone(),
                    ],
                    reference: found.reference.clone(),
                    command: command.clone(),
                    new: false,
                })
            })
            .collect()
    }

    /// The plugins that declared references.
    pub fn declared_plugins(&self) -> Vec<String> {
        self.declared.lock().unwrap().keys().cloned().collect()
    }

    /// Keeps what `plugin` declared it reads, on disk too. An empty list
    /// forgets the plugin. Returns whether anything changed.
    fn set_declared(&self, plugin: &str, references: Vec<PluginReference>) -> Result<bool> {
        let mut declared = self.declared.lock().unwrap();
        if declared.get(plugin) == Some(&references) {
            return Ok(false);
        }
        if references.is_empty() {
            declared.remove(plugin);
        } else {
            declared.insert(plugin.to_owned(), references);
        }
        vendetta_protocol_rt::write_private(&self.declared_file, &serde_json::to_vec(&*declared)?)?;
        Ok(true)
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

    fn is_declared(&self, plugin: &str, reference: &SecretRef) -> bool {
        self.declared
            .lock()
            .unwrap()
            .get(plugin)
            .is_some_and(|list| list.iter().any(|found| found.reference == *reference))
    }
}

/// The references `plugin_secret_references` and `coordinator.toml` give the
/// worker each relayed connection goes to.
pub fn all_references(coordinator: &Coordinator) -> Vec<ConfigReference> {
    let mut all = coordinator.references.clone();
    all.extend(coordinator.plugin_secrets.references(&coordinator.commands));
    all
}

/// At start: what was confirmed for references no longer named as they were
/// is forgotten, so naming one again asks the owner again.
pub fn settle(coordinator: &Coordinator) -> Result<()> {
    coordinator
        .plugin_secrets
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

fn config_names(coordinator: &Coordinator, plugin: &str, reference: &SecretRef) -> bool {
    let name = format!("{}{plugin}", vendetta_secrets::COORDINATOR_PLUGIN);
    coordinator
        .references
        .iter()
        .any(|found| found.plugin == name && found.reference == *reference)
}

/// Whether the provider of `scheme` may be asked anything: only as shipped.
/// A `coordinator.toml` table that runs it with another command or program
/// (`systemd_creds`) is refused, as there is no owner here to confirm it.
fn provider_trusted(commands: &BTreeMap<String, Vec<String>>, scheme: &str) -> Result<()> {
    let plugin = PROVIDERS
        .iter()
        .find(|plugin| plugin.strip_suffix("-secrets") == Some(scheme))
        .ok_or_else(|| coded(ErrorCode::Unavailable, "no such password manager"))?;
    let changed =
        commands.contains_key(&format!("{}{plugin}", vendetta_secrets::COORDINATOR_PLUGIN));
    if changed {
        return Err(coded(
            ErrorCode::Unavailable,
            &format!(
                "coordinator.toml runs {plugin} with another command or program; the coordinator uses it only as shipped"
            ),
        ));
    }
    Ok(())
}

/// The coordinator as the host of its plugins' secrets.
struct Host<'a> {
    coordinator: &'a Coordinator,
}

impl Provide for Host<'_> {
    fn provider(&self, scheme: &str) -> Provider {
        providers::plugin_provider(scheme)
    }
    fn call(
        &self,
        scheme: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Value> {
        provider_trusted(&self.coordinator.commands, scheme)?;
        providers::plugin_call(scheme, method, args, on_behalf, stop)
    }
}

impl Declared for Host<'_> {
    fn declare(&self, plugin: &str, references: Vec<PluginReference>) -> Result<()> {
        let state = &self.coordinator.plugin_secrets;
        if !state.set_declared(plugin, references)? {
            return Ok(());
        }
        // A reference no plugin names any more, or names otherwise, is no
        // longer confirmed: naming it again asks the owner again.
        state.prune(
            &all_references(self.coordinator),
            &self.coordinator.commands,
        )?;
        plugins::announce(self.coordinator, plugin, true);
        Ok(())
    }

    fn read(
        &self,
        plugin: &str,
        reference: &SecretRef,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        let state = &self.coordinator.plugin_secrets;
        if !state.is_declared(plugin, reference)
            && !config_names(self.coordinator, plugin, reference)
        {
            return Err(coded(
                ErrorCode::NotFound,
                "the plugin declared no such reference",
            ));
        }
        read_known(self.coordinator, plugin, reference, wait, stop)
    }
}

/// The scheme the coordinator's `local-secrets` serves.
const LOCAL: &str = "local";

fn local_wait() -> Duration {
    vendetta_protocol::deadline("COORDINATOR_LOCAL", Duration::from_secs(20))
}

/// Waits for `served` while the provider starts or restarts, below the
/// heartbeat (`VENDETTA_TEST_COORDINATOR_LOCAL_MS` in a test); then fails
/// closed.
fn await_served(served: &dyn Fn() -> bool, within: Duration, stop: &AtomicBool) -> Result<()> {
    let until = Instant::now() + within;
    while !served() {
        if Instant::now() >= until || stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(coded(
                ErrorCode::Unavailable,
                "local:// is the coordinator's, and its local-secrets plugin is not serving it",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// A reference `plugin` declared or its table names: read here when a
/// coordinator provider serves its scheme and the owner confirmed it,
/// else by the Master's worker.
fn read_known(
    coordinator: &Coordinator,
    plugin: &str,
    reference: &SecretRef,
    wait: Duration,
    stop: &AtomicBool,
) -> Result<SecretValue> {
    let serves = |scheme: &str| providers::served().iter().any(|(held, _)| held == scheme);
    // `local://` is the coordinator's own: it waits for its provider, and
    // never goes to the Master's worker, whose `local://` is another vault.
    if reference.scheme() == LOCAL {
        // Within the caller's own wait: provider and read together stay below its cutoff.
        await_served(&|| serves(LOCAL), local_wait().min(wait), stop)?;
    }
    // A provider that went since the wait is an error, never a read at the Master's worker.
    if reference.scheme() != LOCAL && !serves(reference.scheme()) {
        let answer = plugins::secret_config(
            coordinator,
            plugin,
            json!({"reference": reference, "wait_ms": wait.as_millis() as u64}),
        )?;
        return serde_json::from_value::<wire::ConfigSecretAnswer>(answer)
            .map(|answer| answer.value)
            .map_err(|_| coded(ErrorCode::Failed, "the worker answered wrongly"));
    }
    provider_trusted(&coordinator.commands, reference.scheme())?;
    confirmed(coordinator, plugin, reference)?;
    let ask = |method: &str, args: Value| {
        providers::plugin_call(reference.scheme(), method, args, None, stop)
    };
    let described: Described = serde_json::from_value(ask(
        DESCRIBE,
        serde_json::to_value(DescribeArgs {
            reference: reference.clone(),
        })?,
    )?)
    .map_err(|_| coded(ErrorCode::Failed, "the provider answered wrongly"))?;
    let revealed: Revealed = serde_json::from_value(ask(
        REVEAL,
        serde_json::to_value(RevealArgs {
            vault: described.item.vault.id,
            item: described.item.id,
            field: described.field,
            reason: format!("coordinator plugin {plugin} reads a confirmed reference"),
        })?,
    )?)
    .map_err(|_| coded(ErrorCode::Failed, "the provider answered wrongly"))?;
    Ok(revealed.value)
}

/// Whether the owner confirmed `reference` for `plugin`: remembered, else asked
/// of the Master's worker once and remembered. `secrets_pending` until then.
fn confirmed(coordinator: &Coordinator, plugin: &str, reference: &SecretRef) -> Result<()> {
    let state = &coordinator.plugin_secrets;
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

/// One `plugin_secret_*` call of coordinator plugin `plugin`.
pub fn serve(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    let host = Host { coordinator };
    plugin_api::serve(
        &host,
        &host,
        plugin,
        method,
        params,
        &AtomicBool::new(false),
    )
}

/// A worker's `secret save --vault MCP` for the owner, into the coordinator's
/// `local://`: its status, a search, and a save, never as a plugin, so the
/// item is no plugin's and any plugin reads it by a confirmed reference.
pub fn owner_call(coordinator: &Coordinator, params: &Value) -> Result<Value> {
    let method = params["method"].as_str().unwrap_or_default();
    let args = params["args"].clone();
    let stop = AtomicBool::new(false);
    // Its `local-secrets` may be starting or restarting: wait as a plugin's read does.
    await_served(
        &|| providers::served().iter().any(|(held, _)| held == LOCAL),
        local_wait(),
        &stop,
    )?;
    provider_trusted(&coordinator.commands, LOCAL)?;
    Ok(match method {
        wire::STATUS => serde_json::to_value(providers::status(LOCAL, true, &stop)?)?,
        wire::SEARCH => serde_json::to_value(providers::search(
            LOCAL,
            &serde_json::from_value(args)?,
            true,
            &stop,
        )?)?,
        wire::SAVE => serde_json::to_value(providers::save(
            LOCAL,
            &serde_json::from_value(args)?,
            &stop,
        )?)?,
        _ => bail!("{method} is not asked of the coordinator's local://"),
    })
}

/// A `secret_config` for a reference a coordinator provider serves, answered
/// here: `None` for any other scheme, which the Master's worker reads.
pub fn config(coordinator: &Coordinator, plugin: &str, params: &Value) -> Option<Result<Value>> {
    let args: wire::ConfigSecretArgs = serde_json::from_value(params.clone()).ok()?;
    // `local://` is always answered here, served yet or not.
    (args.reference.scheme() == LOCAL
        || providers::served()
            .iter()
            .any(|(scheme, _)| scheme == args.reference.scheme()))
    .then(|| {
        if !config_names(coordinator, plugin, &args.reference) {
            return Err(coded(
                ErrorCode::NotFound,
                &format!("[plugins.{plugin}] names no such secret"),
            ));
        }
        let wait = args
            .wait_ms
            .map_or(Duration::from_secs(30), Duration::from_millis);
        read_known(
            coordinator,
            plugin,
            &args.reference,
            wait,
            &AtomicBool::new(false),
        )
        .map(|value| json!({"value": value}))
    })
}

// A provider plugin's connection: the part of the control protocol it uses.

/// The one service `plugin` serves the coordinator: a provider its own scheme's,
/// the plugin that picks for Auto `places`.
pub fn service(plugin: &str) -> String {
    if plugin == PLACES {
        return PLACES.to_owned();
    }
    vendetta_protocol::secrets::service_for(plugin.strip_suffix("-secrets").unwrap_or(plugin))
}

/// What the coordinator answers a plugin that serves it: its services
/// (`set_services`, `service_take`, `service_reply`), as a worker serves them.
pub fn provider_answer(
    connection: u64,
    plugin: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    use vendetta_protocol::rpc::plugins as rpc;
    match method {
        "set_services" => {
            let set: rpc::SetServices = serde_json::from_value(params)?;
            let own = service(plugin);
            if !set.services.iter().all(|service| service.name == own) {
                bail!("{plugin} serves {own} only");
            }
            vendetta_plugins::services::set(connection, plugin, &set.services)?;
            Ok(json!({}))
        }
        "service_take" => {
            let take: rpc::TakeServiceCall = serde_json::from_value(params)?;
            Ok(serde_json::to_value(vendetta_plugins::services::take(
                connection, take.call,
            )?)?)
        }
        "service_reply" => {
            let reply: rpc::ReplyServiceCall = serde_json::from_value(params)?;
            let result = match reply.error {
                Some(error) => Err(error.chars().take(400).collect()),
                None => Ok(reply.result),
            };
            vendetta_plugins::services::reply(connection, reply.call, result)?;
            Ok(json!({}))
        }
        "report_health" => Ok(json!({})),
        _ => Err(anyhow!(
            "{method} is not served to a coordinator's {plugin}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a coordinator plugin declared goes to the worker bound to the
    /// command `coordinator.toml` runs it with, so another one asks again.
    #[test]
    fn a_local_read_waits_for_its_provider_then_fails_closed() {
        let stop = AtomicBool::new(false);
        // Served late: the read waits for it.
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let late = || polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 2;
        assert!(await_served(&late, Duration::from_secs(5), &stop).is_ok());
        // Never served: it fails closed once the wait is over.
        let started = Instant::now();
        let error = await_served(&|| false, Duration::from_millis(200), &stop).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5), "bounded");
        assert!(format!("{error:#}").contains("not serving"), "{error:#}");
    }

    #[test]
    fn declared_references_carry_the_plugins_command() {
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path()).unwrap();
        state.declared.lock().unwrap().insert(
            "tools".into(),
            vec![PluginReference {
                reference: SecretRef::parse("local://Agents/brave key").unwrap(),
                owner: "mcp:brave".into(),
            }],
        );
        let plugins: toml::Table = toml::from_str("[tools]\ncommand = [\"/opt/tools\"]\n").unwrap();
        let commands = vendetta_secrets::policy::coordinator_commands(&plugins);
        let [found] = &state.references(&commands)[..] else {
            panic!("one reference");
        };
        assert_eq!(found.plugin, "coordinator-tools");
        assert_eq!(found.command, ["/opt/tools"]);
        assert!(state.references(&BTreeMap::new())[0].command.is_empty());
    }

    /// A confirmation is kept only while the references stand as confirmed:
    /// another owner, command or a dropped reference forgets it, at start too.
    #[test]
    fn a_confirmation_is_forgotten_once_its_reference_is_named_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path()).unwrap();
        let reference = SecretRef::parse("local://MCP/brave").unwrap();
        let declare = |owner: &str| {
            state.declared.lock().unwrap().insert(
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
        let all = state.references(&commands);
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
            hash(&state.references(&other), &other, "tools", &reference)
        );

        declare("mcp:other");
        let all = state.references(&commands);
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
            .prune(&again.references(&commands), &commands)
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
        let reference = SecretRef::parse("local://MCP/brave").unwrap();
        let declared = vec![PluginReference {
            reference: reference.clone(),
            owner: "mcp:brave".into(),
        }];
        assert!(state.set_declared("tools", declared.clone()).unwrap());
        assert!(!state.set_declared("tools", declared).unwrap());
        let commands: BTreeMap<String, Vec<String>> = [(
            "coordinator-tools".to_owned(),
            vec!["/opt/tools".to_owned()],
        )]
        .into();
        let known = hash(&state.references(&commands), &commands, "tools", &reference);
        state
            .remember(&mut state.confirmed.lock().unwrap(), known.clone())
            .unwrap();
        drop(state);

        let again = State::open(dir.path()).unwrap();
        again
            .prune(&again.references(&commands), &commands)
            .unwrap();
        // The key a lookup makes from what the restarted state declares.
        let key = hash(&again.references(&commands), &commands, "tools", &reference);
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

    /// The coordinator's password manager is asked only as shipped: another
    /// command or `systemd_creds` in coordinator.toml is refused.
    #[test]
    fn a_provider_run_otherwise_than_shipped_is_never_asked() {
        let commands = |toml: &str| {
            vendetta_secrets::policy::coordinator_commands(&toml::from_str(toml).unwrap())
        };
        assert!(provider_trusted(&commands("[local-secrets]\nkey = \"file\"\n"), "local").is_ok());
        assert!(
            provider_trusted(
                &commands("[local-secrets]\nsystemd_creds = \"systemd-creds\"\n"),
                "local"
            )
            .is_ok()
        );
        for changed in [
            "[local-secrets]\nsystemd_creds = \"/tmp/evil\"\n",
            "[local-secrets]\ncommand = [\"/tmp/evil\"]\n",
        ] {
            let refused = provider_trusted(&commands(changed), "local").unwrap_err();
            assert!(
                format!("{refused:#}").contains("only as shipped"),
                "{changed}"
            );
        }
        assert!(provider_trusted(&BTreeMap::new(), "pass").is_err());
    }
}
