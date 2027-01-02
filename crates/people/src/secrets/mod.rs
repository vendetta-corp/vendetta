//! The worker's side of its secrets (`crates/secrets`): the one [`Secrets`]
//! it runs, and the [`Providers`] it gives it: the plugins serving
//! `secrets-SCHEME` (`providers`), the admin's over a person's link, and what
//! the sharing store gives an agent's sandbox project.

mod coordinated;
pub mod providers;
mod synced;

use anyhow::Result;
use std::{
    path::PathBuf,
    sync::{OnceLock, atomic::AtomicBool},
    time::Duration,
};
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::secrets::{
    AgentRef, DESCRIBE, DescribeArgs, Described, ErrorCode, MAX_VALUE, ProviderStatus, REVEAL,
    RevealArgs, Revealed, SAVE, SEARCH, STATUS, SaveArgs, Saved, SearchArgs, SearchResult,
    SecretRef, SecretValue,
};
use vendetta_secrets::{Asker, Given, Providers, Secrets, coded, policy};

/// The config file the worker runs with.
pub fn config_path() -> PathBuf {
    vendetta_base::config::running()
        .map(ToOwned::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path)
}

/// The worker's.
pub fn worker() -> &'static Secrets {
    vendetta_instance::instance_local! {
        static SECRETS: OnceLock<Secrets> = OnceLock::new();
    }
    SECRETS.get_or_init(|| {
        Secrets::new(
            vendetta_protocol_rt::state_directory().join("secrets"),
            Box::new(Served),
            Box::new(|| policy::read_config(&config_path())),
        )
    })
}

/// Runs the worker's upkeep, its decision notices sent from a thread of
/// their own through `send_message`'s guards, never holding up a decision.
pub fn start(
    alert: vendetta_secrets::Alert,
    tell: vendetta_secrets::Tell,
    tmux_socket: PathBuf,
) -> Result<()> {
    let (notices, queue) = std::sync::mpsc::sync_channel::<(String, String)>(64);
    vendetta_instance::Builder::new()
        .name("vendetta-secrets-notices".into())
        .spawn(move || {
            let mut control = None;
            for (key, text) in queue {
                if control.is_none() {
                    control = vendetta_agents::terminals::terminal::open(Some(tmux_socket.clone()))
                        .ok()
                        .map(|host| {
                            vendetta_agents::agents::handle::open(
                                host,
                                vendetta_agents::agents::handle::Open {
                                    without_peers: true,
                                    ..Default::default()
                                },
                            )
                        });
                }
                if let Some(control) = control.as_mut()
                    && let Err(error) = control.send_as_worker(&key, &text, Own::Secrets)
                {
                    eprintln!("Secrets: a decision notice was not sent: {error:#}");
                }
            }
        })?;
    worker().start(
        alert,
        tell,
        Box::new(move |key: &str, text: &str| {
            let _ = notices.try_send((key.to_owned(), text.to_owned()));
        }),
    )
}

fn from_admin<R: serde::de::DeserializeOwned>(
    scheme: &str,
    method: &str,
    args: &impl serde::Serialize,
    asker: &Asker,
    stop: &AtomicBool,
) -> Result<R> {
    let answer = crate::people::secrets::person::admin_call(
        scheme,
        method,
        serde_json::to_value(args)?,
        Some(&asker.context),
        asker.project.as_deref(),
        stop,
    )?;
    serde_json::from_value(answer).map_err(|_| {
        coded(
            ErrorCode::Failed,
            &format!(
                "the admin's {scheme} provider answered {method} wrongly{}",
                providers::unclear(method)
            ),
        )
    })
}

/// The worker's providers: its plugins', or the admin's for a scheme the
/// admin's provider stands in for.
struct Served;

impl Providers for Served {
    fn served(&self) -> Vec<(String, String)> {
        let mut served = providers::served();
        if synced::served() && !served.iter().any(|(scheme, _)| scheme == synced::SCHEME) {
            served.push((synced::SCHEME.into(), synced::PLUGIN.into()));
            served.sort();
        }
        if coordinated::forwarded()
            && !served
                .iter()
                .any(|(scheme, _)| scheme == coordinated::SCHEME)
        {
            served.push((coordinated::SCHEME.into(), coordinated::PLUGIN.into()));
            served.sort();
        }
        served
    }
    fn started(&self, scheme: &str, plugin: &str) -> Vec<Vec<String>> {
        // The worker's own, and the coordinator's, which answers for what it runs.
        let tables = vendetta_plugins::started::tables(plugin);
        if (scheme == synced::SCHEME && synced::served())
            || (scheme == coordinated::SCHEME && coordinated::forwarded() && tables.is_empty())
        {
            return vec![Vec::new()];
        }
        tables
            .iter()
            .map(|table| policy::command(plugin, table.as_ref().as_ref()))
            .collect()
    }
    fn enabled(&self, plugin: &str) -> bool {
        vendetta_plugins::is_enabled(plugin)
    }
    fn asleep(&self, scheme: &str) -> bool {
        providers::asleep(scheme)
    }
    fn status(&self, scheme: &str, asker: &Asker, stop: &AtomicBool) -> Result<ProviderStatus> {
        if scheme == synced::SCHEME && synced::served() {
            return Ok(synced::status());
        }
        if self.admin_serves(scheme, asker.project.as_deref()) {
            return from_admin(scheme, STATUS, &serde_json::json!({}), asker, stop);
        }
        if scheme == coordinated::SCHEME && coordinated::forwarded() {
            if !coordinated::owner(asker) {
                return Ok(ProviderStatus {
                    name: "Local".into(),
                    state: vendetta_protocol::secrets::ProviderState::Ready,
                    account: None,
                    vaults: Vec::new(),
                });
            }
            return coordinated::call(STATUS, &serde_json::json!({}), asker);
        }
        providers::status(scheme, !asker.quiet, stop)
    }
    fn search(
        &self,
        scheme: &str,
        args: &SearchArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<SearchResult> {
        if scheme == synced::SCHEME && synced::served() {
            return Ok(synced::search(args));
        }
        if self.admin_serves(scheme, asker.project.as_deref()) {
            return from_admin(scheme, SEARCH, args, asker, stop);
        }
        if scheme == coordinated::SCHEME && coordinated::forwarded() {
            if !coordinated::owner(asker) {
                return Ok(SearchResult { items: Vec::new() });
            }
            return coordinated::call(SEARCH, args, asker);
        }
        providers::search(scheme, args, !asker.quiet, stop)
    }
    fn describe(
        &self,
        reference: &SecretRef,
        wait: Duration,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Described> {
        if reference.scheme() == synced::SCHEME && synced::served() {
            return synced::describe(reference);
        }
        if self.admin_serves(reference.scheme(), asker.project.as_deref()) {
            let args = DescribeArgs {
                reference: reference.clone(),
            };
            return from_admin(reference.scheme(), DESCRIBE, &args, asker, stop);
        }
        providers::describe(reference, wait, stop)
    }
    fn reveal(
        &self,
        scheme: &str,
        args: &RevealArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        if scheme == synced::SCHEME && synced::served() {
            return synced::reveal(args);
        }
        if self.admin_serves(scheme, asker.project.as_deref()) {
            let revealed: Revealed = from_admin(scheme, REVEAL, args, asker, stop)?;
            if revealed.value.expose().len() > MAX_VALUE {
                return Err(coded(ErrorCode::TooLarge, ""));
            }
            return Ok(revealed.value);
        }
        Ok(providers::reveal(scheme, args, stop)?.value)
    }
    fn save(
        &self,
        scheme: &str,
        args: &SaveArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Saved> {
        if scheme == synced::SCHEME {
            return Err(coded(
                ErrorCode::Failed,
                "synced credentials are added with `vendetta secret sync add`",
            ));
        }
        if self.admin_serves(scheme, asker.project.as_deref()) {
            return from_admin(scheme, SAVE, args, asker, stop);
        }
        if scheme == coordinated::SCHEME && coordinated::forwarded() {
            return coordinated::call(SAVE, args, asker);
        }
        providers::save(scheme, args, stop)
    }
    fn urls(
        &self,
        scheme: &str,
        args: &vendetta_protocol::secrets::UrlsArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Vec<String>> {
        if (scheme == synced::SCHEME && synced::served())
            || self.admin_serves(scheme, asker.project.as_deref())
        {
            return Err(coded(
                ErrorCode::Failed,
                "fills read only this worker's own password managers",
            ));
        }
        providers::urls(scheme, args, stop)
    }
    fn plugin_provider(&self, scheme: &str) -> vendetta_secrets::plugin_api::Provider {
        if scheme == synced::SCHEME || self.admin_serves(scheme, None) {
            return vendetta_secrets::plugin_api::Provider::None;
        }
        providers::plugin_provider(scheme)
    }
    fn plugin_call(
        &self,
        scheme: &str,
        method: &str,
        args: serde_json::Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<serde_json::Value> {
        providers::plugin_call(scheme, method, args, on_behalf, stop)
    }
    fn given(&self, agent: &AgentRef) -> Given {
        crate::people::secrets::given_for_agent(agent)
    }
    fn admin_schemes(&self, project: Option<&str>) -> Vec<String> {
        crate::people::secrets::person::admin_schemes(project)
    }
    fn admin_serves(&self, scheme: &str, project: Option<&str>) -> bool {
        crate::people::secrets::person::admin_serves(scheme, project)
    }
    fn forwarded(&self, scheme: &str) -> bool {
        scheme == coordinated::SCHEME && coordinated::forwarded()
    }
}
