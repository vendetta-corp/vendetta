//! Everything `tools` on the coordinator still takes of secrets, and nothing
//! else does: the supervised `local-secrets` that keeps its items
//! (`plugin_secret_*`), what it declared it reads, and the owner's
//! `secret save --vault MCP` into the coordinator's `local://`. It all goes
//! with `tools`, and with it `local-secrets`' `standalone` in the manifest and
//! a worker's `secrets/coordinated.rs`.

use super::{app_secrets, plugins, serve::Coordinator};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_people::secrets::providers;
use vendetta_protocol::secrets::{
    self as wire, ConfigReference, ErrorCode, PluginReference, SecretRef, SecretValue,
};
use vendetta_secrets::{
    coded,
    plugin_api::{self, Declared, Provide, Provider},
};

/// The plugins this coordinator runs as password managers.
pub const PROVIDERS: &[&str] = &["local-secrets"];

/// The scheme the coordinator's `local-secrets` serves.
const LOCAL: &str = "local";

pub fn is_provider(plugin: &str) -> bool {
    PROVIDERS.contains(&plugin)
}

/// What each coordinator plugin declared it reads: references, never values.
pub struct State {
    declared_file: PathBuf,
    pub(super) declared: Mutex<BTreeMap<String, Vec<PluginReference>>>,
}

impl State {
    pub fn open(dir: &std::path::Path) -> Result<Self> {
        let declared_file = dir.join("secrets-declared.json");
        let declared = std::fs::read(&declared_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Ok(Self {
            declared: Mutex::new(declared),
            declared_file,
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
    pub(super) fn set_declared(
        &self,
        plugin: &str,
        references: Vec<PluginReference>,
    ) -> Result<bool> {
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

    fn is_declared(&self, plugin: &str, reference: &SecretRef) -> bool {
        self.declared
            .lock()
            .unwrap()
            .get(plugin)
            .is_some_and(|list| list.iter().any(|found| found.reference == *reference))
    }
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
        let state = &self.coordinator.tools_secrets;
        if !state.set_declared(plugin, references)? {
            return Ok(());
        }
        // A reference no plugin names any more, or names otherwise, is no
        // longer confirmed: naming it again asks the owner again.
        app_secrets::settle(self.coordinator)?;
        plugins::announce(self.coordinator, plugin, true);
        Ok(())
    }

    fn read(
        &self,
        plugin: &str,
        reference: &SecretRef,
        wait: Duration,
        _stop: &AtomicBool,
    ) -> Result<SecretValue> {
        let state = &self.coordinator.tools_secrets;
        if !state.is_declared(plugin, reference)
            && !app_secrets::config_names(self.coordinator, plugin, reference)
        {
            return Err(coded(
                ErrorCode::NotFound,
                "the plugin declared no such reference",
            ));
        }
        app_secrets::read(self.coordinator, plugin, reference, wait)
    }
}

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

// A provider plugin's connection: the part of the control protocol it uses.

/// The one service provider `plugin` serves the coordinator: its own scheme's.
pub fn service(plugin: &str) -> String {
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

    /// What a coordinator plugin declared goes to the worker bound to the
    /// command `coordinator.toml` runs it with, so another one asks again.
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
