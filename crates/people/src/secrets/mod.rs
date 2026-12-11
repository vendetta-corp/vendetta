//! The worker's side of its secrets (`crates/secrets`): the one [`Secrets`]
//! it runs, and the [`Providers`] it gives it: the plugins serving
//! `secrets-SCHEME` (`providers`), the admin's over a person's link, and what
//! the sharing store gives an agent's sandbox project.

pub mod providers;
mod synced;

use anyhow::Result;
use std::{
    path::PathBuf,
    sync::{OnceLock, atomic::AtomicBool},
    time::Duration,
};
use vendetta_protocol::secrets::{
    AgentRef, DESCRIBE, DescribeArgs, Described, ErrorCode, Item, MAX_VALUE, ProviderStatus,
    REVEAL, RevealArgs, Revealed, SAVE, SEARCH, STATUS, SaveArgs, Saved, SearchArgs, SearchResult,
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
            vendetta_protocol::state_directory().join("secrets"),
            Box::new(Served),
            Box::new(|| policy::read_config(&config_path())),
            Box::new(config_path),
        )
    })
}

/// Runs the worker's upkeep, its decision notices sent from a thread of
/// their own through `send_message`'s guards, never holding up a decision.
pub fn start(alert: vendetta_secrets::Alert, tmux_socket: PathBuf) -> Result<()> {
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
                    && let Err(error) = control.send_as_worker(&key, &text, "Vendetta secrets")
                {
                    eprintln!("Secrets: a decision notice was not sent: {error:#}");
                }
            }
        })?;
    worker().start(
        alert,
        Box::new(move |key: &str, text: &str| {
            let _ = notices.try_send((key.to_owned(), text.to_owned()));
        }),
    )
}

/// Keeps the Secrets settings page current: `changed` publishes the
/// worker's own UI again.
pub fn start_page(
    chats: impl Fn() -> Vec<String> + Send + 'static,
    changed: impl Fn() + Send + 'static,
) {
    // A chat's approvals row says where its `secret_approvals` comes from.
    vendetta_secrets::page::mark_with(|row, key| {
        if let Ok(layers) = vendetta_base::settings::shared::Layers::read(&config_path()) {
            vendetta_base::settings::edit::mark(row, &layers, key);
        }
    });
    vendetta_secrets::page::start(worker(), chats, changed);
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
            &format!("the admin's {scheme} provider answered {method} wrongly"),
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
        served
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
    ) -> Result<Item> {
        if scheme == synced::SCHEME {
            return Err(coded(
                ErrorCode::Failed,
                "synced credentials are added with `vendetta secret sync add`",
            ));
        }
        if self.admin_serves(scheme, asker.project.as_deref()) {
            let saved: Saved = from_admin(scheme, SAVE, args, asker, stop)?;
            return Ok(saved.item);
        }
        Ok(providers::save(scheme, args, stop)?.item)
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
    fn given(&self, agent: &AgentRef) -> Given {
        crate::people::secrets::given_for_agent(agent)
    }
    fn admin_schemes(&self, project: Option<&str>) -> Vec<String> {
        crate::people::secrets::person::admin_schemes(project)
    }
    fn admin_serves(&self, scheme: &str, project: Option<&str>) -> bool {
        crate::people::secrets::person::admin_serves(scheme, project)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    #[test]
    fn the_secrets_pages_pass_the_workers_checks() {
        for (connection, (contribution, mut page)) in
            (7_401..).zip(vendetta_secrets::page::samples::pages())
        {
            page["page"] = json!(vendetta_secrets::page::PAGE);
            let plugin = format!("secrets-page-test-{connection}");
            vendetta_plugins::ui::set_page(connection, &plugin, &page).expect("the page passes");
            vendetta_plugins::ui::set_contributions(
                connection,
                &plugin,
                &json!([contribution]),
                &Value::Null,
                &Value::Null,
            )
            .expect("the contribution passes");
            vendetta_plugins::ui::forget(connection);
        }
    }
}
