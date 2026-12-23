//! Plugin secrets (docs/protocol.md, "Plugin secrets"): the four methods a
//! supervised plugin calls to keep items of its own in a provider and to read
//! references the owner confirmed. The worker and the coordinator run this
//! one implementation; each gives it its providers ([`Provide`]) and how it
//! reads a confirmed reference ([`Declared`]). Values pass only in an answer.

use crate::coded;
use anyhow::{Result, anyhow};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::atomic::AtomicBool, time::Duration};
use vendetta_protocol::secrets::{
    self as wire, DESCRIBE, DescribeArgs, Described, ErrorCode, MAX_REFERENCES, MAX_VALUE, REVEAL,
    RevealArgs, Revealed, SAVE, SaveArgs, Saved, SecretRef, SecretValue, UPDATE, UpdateArgs,
    on_behalf_of,
};

/// Declared references at most, and a declaration's owner label at most.
const MAX_DECLARED: usize = 256;
const MAX_OWNER: usize = 128;
/// How long a read waits for the owner's confirmation or a provider when it names no wait.
const READ_WAIT: Duration = Duration::from_secs(30);
const MAX_WAIT: Duration = Duration::from_secs(60);

/// What a scheme's provider is, here, for items a plugin keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// No plugin serves the scheme.
    None,
    /// A plugin that serves the scheme is enabled and has not declared yet.
    Starting,
    /// It serves the scheme but keeps no owners: it cannot hold plugin items.
    Plain,
    /// It serves `update` and keeps each item's owner.
    Owning,
}

/// The providers a host runs: found by scheme, called as the host itself,
/// on behalf of a plugin when `on_behalf` names one ([`on_behalf_of`]).
pub trait Provide: Send + Sync {
    fn provider(&self, scheme: &str) -> Provider;
    fn call(
        &self,
        scheme: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Value>;
}

/// The references plugins declare, and reading one the owner confirmed.
pub trait Declared: Send + Sync {
    /// Replaces what `plugin` declared before.
    fn declare(&self, plugin: &str, references: Vec<wire::PluginReference>) -> Result<()>;
    /// The value of a reference `plugin` declared: `secrets_pending` until
    /// the owner confirmed it, `secrets_not_found` when it declared none such.
    fn read(
        &self,
        plugin: &str,
        reference: &SecretRef,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<SecretValue>;
}

fn args<T: DeserializeOwned>(params: Value) -> Result<T> {
    let params = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(params).map_err(|error| anyhow!("Invalid arguments: {error}"))
}

/// Whether `method` is one of these.
pub fn serves(method: &str) -> bool {
    matches!(
        method,
        wire::PLUGIN_SECRET_SAVE
            | wire::PLUGIN_SECRET_UPDATE
            | wire::PLUGIN_SECRET_READ
            | wire::PLUGIN_SECRET_REFERENCES
    )
}

/// The scheme and vault of `SCHEME://VAULT`.
fn vault_of(text: &str) -> Result<(String, String)> {
    let parsed = SecretRef::parse(&format!("{}/_", text.trim_end_matches('/')))
        .map_err(|_| anyhow!("A vault is SCHEME://VAULT"))?;
    anyhow::ensure!(
        text.trim_end_matches('/').matches('/').count() == 2,
        "A vault is SCHEME://VAULT"
    );
    Ok((parsed.scheme().to_owned(), parsed.vault().to_owned()))
}

fn check_fields(fields: &BTreeMap<String, SecretValue>) -> Result<()> {
    anyhow::ensure!(
        (1..=MAX_REFERENCES).contains(&fields.len()),
        "A call names 1 to {MAX_REFERENCES} fields"
    );
    for (name, value) in fields {
        anyhow::ensure!(
            !name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control),
            "A field's name is 1 to 64 bytes"
        );
        if value.expose().len() > MAX_VALUE {
            return Err(coded(ErrorCode::TooLarge, ""));
        }
    }
    Ok(())
}

/// How long a save or update waits for a provider no plugin is known to start
/// (`VENDETTA_TEST_PLUGIN_PROVIDER_MS` in a test).
fn declaring() -> Duration {
    vendetta_protocol::timer("PLUGIN_PROVIDER", Duration::from_secs(3))
}

/// How long it waits for an enabled provider that is still starting, as long
/// as the coordinator waits for its own (`VENDETTA_TEST_PLUGIN_STARTING_MS`).
fn starting() -> Duration {
    vendetta_protocol::timer("PLUGIN_STARTING", Duration::from_secs(20))
}

/// `scheme`'s provider, waiting for one that has not declared yet (a plugin
/// and its provider start together): a few seconds for none known, longer for
/// an enabled one still starting, and never past `cap` or after `stop`.
fn settled(
    provide: &dyn Provide,
    scheme: &str,
    stop: &AtomicBool,
    cap: Option<std::time::Instant>,
) -> Provider {
    let begun = std::time::Instant::now();
    let mut state = provide.provider(scheme);
    while matches!(state, Provider::None | Provider::Starting) {
        let allowed = if state == Provider::Starting {
            starting()
        } else {
            declaring()
        };
        if begun.elapsed() >= allowed
            || cap.is_some_and(|cap| std::time::Instant::now() >= cap)
            || stop.load(std::sync::atomic::Ordering::Acquire)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        state = provide.provider(scheme);
    }
    state
}

fn owning(provide: &dyn Provide, scheme: &str, stop: &AtomicBool) -> Result<()> {
    match settled(provide, scheme, stop, None) {
        Provider::Owning => Ok(()),
        Provider::None | Provider::Starting => Err(coded(
            ErrorCode::Unavailable,
            &format!("no provider serves {scheme}://"),
        )),
        Provider::Plain => Err(coded(
            ErrorCode::Unavailable,
            &format!(
                "{scheme}:// cannot hold a plugin's items: its provider serves no update (use local://)"
            ),
        )),
    }
}

fn typed<T: DeserializeOwned>(answer: Value, scheme: &str, method: &str) -> Result<T> {
    serde_json::from_value(answer).map_err(|_| {
        coded(
            ErrorCode::Failed,
            &format!("the {scheme} provider answered {method} wrongly"),
        )
    })
}

/// The item `reference` names, as plugin `behalf` sees it: a provider that
/// keeps owners shows a plugin its own items alone.
fn describe(
    provide: &dyn Provide,
    reference: &SecretRef,
    behalf: &str,
    stop: &AtomicBool,
) -> Result<Described> {
    let answer = provide.call(
        reference.scheme(),
        DESCRIBE,
        serde_json::to_value(DescribeArgs {
            reference: reference.clone(),
        })?,
        Some(behalf),
        stop,
    )?;
    typed(answer, reference.scheme(), DESCRIBE)
}

fn code_of(error: &anyhow::Error) -> Option<ErrorCode> {
    ErrorCode::of(&format!("{error:#}"))
}

/// One call of plugin `plugin`'s, which the host found from the kernel's peer.
pub fn serve(
    provide: &dyn Provide,
    declared: &dyn Declared,
    plugin: &str,
    method: &str,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let behalf = on_behalf_of(plugin);
    match method {
        wire::PLUGIN_SECRET_SAVE => {
            let call: wire::PluginSecretSaveArgs = args(params)?;
            let (scheme, vault) = vault_of(&call.vault)?;
            anyhow::ensure!(
                !call.title.trim().is_empty()
                    && call.title.len() <= 256
                    && !call.title.chars().any(char::is_control),
                "A title is 1 to 256 bytes, no control characters"
            );
            check_fields(&call.fields)?;
            // Before the item exists: once it does, the answer names it.
            let reference = SecretRef::new(&scheme, &vault, &call.title, None)
                .map_err(|_| coded(ErrorCode::Failed, "no reference can name the item"))?;
            owning(provide, &scheme, stop)?;
            let save = SaveArgs {
                vault: vault.clone(),
                title: call.title.clone(),
                username: None,
                urls: Vec::new(),
                fields: call.fields,
                note: None,
                reason: call
                    .reason
                    .unwrap_or_else(|| format!("{plugin} saves an item")),
            };
            let answer = provide.call(
                &scheme,
                SAVE,
                serde_json::to_value(save)?,
                Some(&behalf),
                stop,
            )?;
            // The provider answered, so the item is there, whatever the answer holds.
            if let Err(error) = typed::<Saved>(answer, &scheme, SAVE) {
                eprintln!("Secrets: an item was saved, but {error:#}");
            }
            Ok(json!({"reference": reference}))
        }
        wire::PLUGIN_SECRET_UPDATE => {
            let call: wire::PluginSecretUpdateArgs = args(params)?;
            check_fields(&call.fields)?;
            owning(provide, call.reference.scheme(), stop)?;
            let found = describe(provide, &call.reference, &behalf, stop)?;
            let update = UpdateArgs {
                vault: found.item.vault.id,
                item: found.item.id,
                fields: call.fields,
                reason: call
                    .reason
                    .unwrap_or_else(|| format!("{plugin} updates an item")),
            };
            let answer = provide.call(
                call.reference.scheme(),
                UPDATE,
                serde_json::to_value(update)?,
                Some(&behalf),
                stop,
            )?;
            let _: Saved = typed(answer, call.reference.scheme(), UPDATE)?;
            Ok(json!({}))
        }
        wire::PLUGIN_SECRET_READ => {
            let call: wire::PluginSecretReadArgs = args(params)?;
            let wait = call
                .wait_ms
                .map_or(READ_WAIT, Duration::from_millis)
                .min(MAX_WAIT);
            let reference = &call.reference;
            // One deadline for the provider and the confirmation together.
            let until = std::time::Instant::now() + wait;
            if settled(provide, reference.scheme(), stop, Some(until)) == Provider::Owning {
                // An item this plugin saved: its provider answers it alone.
                let owned = describe(provide, reference, &behalf, stop).and_then(|found| {
                    let answer = provide.call(
                        reference.scheme(),
                        REVEAL,
                        serde_json::to_value(RevealArgs {
                            vault: found.item.vault.id,
                            item: found.item.id,
                            field: found.field,
                            reason: format!("{plugin} reads an item of its own"),
                        })?,
                        Some(&behalf),
                        stop,
                    )?;
                    let revealed: Revealed = typed(answer, reference.scheme(), REVEAL)?;
                    if revealed.value.expose().len() > MAX_VALUE {
                        return Err(coded(ErrorCode::TooLarge, ""));
                    }
                    Ok(revealed.value)
                });
                match owned {
                    Ok(value) => return Ok(json!({"value": value})),
                    // Not found or not this plugin's: perhaps a reference it declared.
                    Err(error)
                        if matches!(
                            code_of(&error),
                            Some(ErrorCode::Denied | ErrorCode::NotFound)
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
            let left = until.saturating_duration_since(std::time::Instant::now());
            let value = declared.read(plugin, reference, left, stop)?;
            Ok(json!({"value": value}))
        }
        wire::PLUGIN_SECRET_REFERENCES => {
            let call: wire::PluginSecretReferencesArgs = args(params)?;
            anyhow::ensure!(
                call.references.len() <= MAX_DECLARED,
                "A plugin declares at most {MAX_DECLARED} references"
            );
            for found in &call.references {
                anyhow::ensure!(
                    !found.owner.is_empty()
                        && found.owner.len() <= MAX_OWNER
                        && !found.owner.chars().any(char::is_control),
                    "A reference's owner is 1 to {MAX_OWNER} bytes"
                );
            }
            declared.declare(plugin, call.references)?;
            Ok(json!({}))
        }
        _ => Err(anyhow!("Unknown method {method}")),
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
