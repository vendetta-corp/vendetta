//! The credentials synced to this worker as a provider of its own, scheme
//! `synced` (docs/coordinator.md, "Synced credentials"): one vault, `synced`,
//! whose items are the credentials sealed to this worker, each read as
//! `synced://synced/NAME` (field `password`). Through it, and so through
//! the policy, grants, and approvals every provider's values take, a synced
//! credential reaches agents here and in this worker's sandboxes; never a file.

use anyhow::{Result, bail};
use vendetta_protocol::secrets::{
    DEFAULT_FIELD, Described, ErrorCode, Item, ProviderState, ProviderStatus, RevealArgs,
    SearchArgs, SearchResult, SecretRef, SecretValue, Vault, VaultName,
};
use vendetta_secrets::coded;

pub(super) const SCHEME: &str = vendetta_secrets::policy::SYNCED_PROVIDER.0;
const VAULT: &str = "synced";
/// The plugin a trusted list names for it: the worker itself.
pub(super) const PLUGIN: &str = vendetta_secrets::policy::SYNCED_PROVIDER.1;

/// The credentials offered as items: not a run-once plugin's own login
/// (`plugin.NAME`), which its worker alone opens.
fn offered() -> Vec<String> {
    let mut held = crate::credentials::held();
    held.retain(|name| !name.starts_with("plugin."));
    held
}

/// Whether this worker serves it: once it joined a coordinator.
pub(super) fn served() -> bool {
    vendetta_base::enrollment::worker_id().is_some()
}

fn vault() -> VaultName {
    VaultName {
        id: VAULT.into(),
        name: VAULT.into(),
    }
}

fn item(name: &str) -> Item {
    Item {
        id: name.to_owned(),
        vault: vault(),
        title: name.to_owned(),
        kind: "custom".into(),
        fields: vec![DEFAULT_FIELD.into()],
        username: None,
        urls: Vec::new(),
    }
}

pub(super) fn status() -> ProviderStatus {
    ProviderStatus {
        name: "Synced credentials".into(),
        state: ProviderState::Ready,
        account: None,
        vaults: vec![Vault {
            id: VAULT.into(),
            name: VAULT.into(),
            writable: false,
        }],
    }
}

pub(super) fn search(args: &SearchArgs) -> SearchResult {
    let wanted = args
        .vaults
        .as_ref()
        .is_none_or(|vaults| vaults.iter().any(|vault| vault == VAULT));
    let query = args.query.to_lowercase();
    let items = if wanted {
        offered()
            .into_iter()
            .filter(|name| name.contains(&query))
            .take(args.limit)
            .map(|name| item(&name))
            .collect()
    } else {
        Vec::new()
    };
    SearchResult { items }
}

fn named(vault: &str, name: &str, field: &str) -> Result<String> {
    if vault != VAULT || field != DEFAULT_FIELD {
        return Err(coded(
            ErrorCode::NotFound,
            "a synced credential is synced://synced/NAME",
        ));
    }
    if !offered().iter().any(|held| held == name) {
        return Err(coded(
            ErrorCode::NotFound,
            "no such credential is synced to this worker",
        ));
    }
    Ok(name.to_owned())
}

pub(super) fn describe(reference: &SecretRef) -> Result<Described> {
    let name = named(
        reference.vault(),
        reference.item(),
        reference.field_or_default(),
    )?;
    Ok(Described {
        item: item(&name),
        field: DEFAULT_FIELD.into(),
    })
}

pub(super) fn reveal(args: &RevealArgs) -> Result<SecretValue> {
    let name = named(&args.vault, &args.item, &args.field)?;
    let Some(value) = crate::credentials::value(&name)? else {
        return Err(coded(
            ErrorCode::NotFound,
            "no such credential is synced to this worker",
        ));
    };
    let Ok(text) = String::from_utf8(value) else {
        bail!("secrets_failed: {name} is not text");
    };
    Ok(SecretValue::new(text))
}
