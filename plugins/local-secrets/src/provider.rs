//! The methods of `secrets-local`: every one is the worker's or the
//! coordinator's alone. A call made on behalf of a plugin (`on_behalf`
//! `plugin:NAME`, set by the host from the plugin's connection) sees and
//! changes only the items that plugin saved; `update` takes no other.

use crate::{
    fault::{self, Fault},
    key::{self, Creds},
    vault::{Item, Store, Vault, valid_name},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{path::PathBuf, sync::atomic::AtomicBool};
use vendetta_protocol::{
    Caller, CallerKind,
    secrets::{
        DESCRIBE, DescribeArgs, Described, MAX_VALUE, ProviderState, ProviderStatus, REVEAL,
        RevealArgs, Revealed, SAVE, SEARCH, STATUS, SaveArgs, Saved, SearchArgs, SearchResult,
        SecretRef, SecretValue, UPDATE, UpdateArgs, Vault as VaultInfo, VaultName,
    },
};

/// What a vault holds at most: a token set is a handful of items.
const MAX_ITEMS: usize = 1000;
/// The name shown to the owner.
pub const NAME: &str = "Local secrets";

pub struct Provider {
    root: PathBuf,
    creds: Creds,
    store: Option<Store>,
}

fn args<T: DeserializeOwned>(value: Value) -> Result<T, Fault> {
    serde_json::from_value(value).map_err(|_| Fault::failed("invalid arguments"))
}

fn answer<T: Serialize>(value: T) -> Result<Value, Fault> {
    serde_json::to_value(value).map_err(|_| Fault::failed("the answer could not be written"))
}

impl Provider {
    pub fn new(root: PathBuf, creds: Creds) -> Self {
        Self {
            root,
            creds,
            store: None,
        }
    }

    /// The vaults' store, its key opened at the first need.
    fn store(&mut self) -> Result<&Store, Fault> {
        if self.store.is_none() {
            private_dir(&self.root).map_err(|_| fault::STORE)?;
            let key = key::open(&self.root, &self.creds)?;
            self.store = Some(Store::new(self.root.join("vaults"), key)?);
        }
        Ok(self.store.as_ref().expect("opened above"))
    }

    /// The value `reference` names, as a worker reads it: describe, then reveal.
    pub(crate) fn value(&mut self, reference: &SecretRef) -> Result<SecretValue, Fault> {
        let asked = DescribeArgs {
            reference: reference.clone(),
        };
        let described = self.describe(asked, None)?;
        let asked = RevealArgs {
            vault: described.item.vault.id,
            item: described.item.id,
            field: described.field,
            reason: "the coordinator reads a confirmed reference".into(),
        };
        Ok(self.reveal(asked, None)?.value)
    }

    pub fn handle(
        &mut self,
        method: &str,
        value: Value,
        caller: &Caller,
        _stop: &AtomicBool,
    ) -> Result<Value, Fault> {
        if caller.kind != CallerKind::Worker {
            return Err(fault::WORKER_ONLY);
        }
        // A plugin's call, or the owner's side's; anyone else is refused,
        // never taken as the owner's.
        let behalf = match caller.on_behalf.as_deref() {
            Some(who) if who.starts_with("plugin:") => Some(who),
            Some(_) => return Err(fault::UNKNOWN_BEHALF),
            None => None,
        };
        match method {
            STATUS => answer(self.status()),
            SEARCH => answer(self.search(args(value)?, behalf)?),
            DESCRIBE => answer(self.describe(args(value)?, behalf)?),
            REVEAL => {
                let revealed = self.reveal(args(value)?, behalf)?;
                answer(revealed)
            }
            SAVE => answer(self.save(args(value)?, behalf)?),
            UPDATE => answer(self.update(args(value)?, behalf)?),
            _ => Err(Fault::failed("unknown method")),
        }
    }

    fn status(&mut self) -> ProviderStatus {
        let root = self.root.clone();
        match self.store() {
            Err(error) => ProviderStatus::failed(NAME.to_owned(), &anyhow::anyhow!("{error}")),
            Ok(store) => {
                // Read after the store opened: the first call makes the key.
                let by = key::sealed_by(&root);
                ProviderStatus {
                    name: NAME.to_owned(),
                    state: ProviderState::Ready,
                    account: Some(by.to_owned()),
                    vaults: store
                        .names()
                        .into_iter()
                        .map(|name| VaultInfo {
                            id: name.clone(),
                            name,
                            writable: true,
                        })
                        .collect(),
                }
            }
        }
    }

    fn search(&mut self, search: SearchArgs, behalf: Option<&str>) -> Result<SearchResult, Fault> {
        let store = self.store()?;
        let query = search.query.to_lowercase();
        let mut items = Vec::new();
        for name in store.names() {
            if search
                .vaults
                .as_ref()
                .is_some_and(|vaults| !vaults.contains(&name))
            {
                continue;
            }
            let Some(vault) = store.read(&name)? else {
                continue;
            };
            items.extend(
                vault
                    .items
                    .iter()
                    .filter(|item| {
                        visible(item, behalf) && item.title.to_lowercase().contains(&query)
                    })
                    .map(|item| view(&name, item)),
            );
        }
        items.truncate(search.limit);
        Ok(SearchResult { items })
    }

    /// The item a reference names, by id first, else exact title.
    fn find<'a>(vault: &'a Vault, item: &str) -> Option<&'a Item> {
        vault
            .items
            .iter()
            .find(|found| found.id == item)
            .or_else(|| vault.items.iter().find(|found| found.title == item))
    }

    fn describe(&mut self, call: DescribeArgs, behalf: Option<&str>) -> Result<Described, Fault> {
        let reference = call.reference;
        let store = self.store()?;
        if !valid_name(reference.vault()) {
            return Err(fault::NOT_FOUND);
        }
        let vault = store.read(reference.vault())?.ok_or(fault::NOT_FOUND)?;
        let item = Self::find(&vault, reference.item())
            .filter(|item| visible(item, behalf))
            .ok_or(fault::NOT_FOUND)?;
        // The field is checked at `reveal`: an item to update needs no `password`.
        let field = reference.field_or_default().to_owned();
        Ok(Described {
            item: view(reference.vault(), item),
            field,
        })
    }

    fn reveal(&mut self, call: RevealArgs, behalf: Option<&str>) -> Result<Revealed, Fault> {
        let store = self.store()?;
        let vault = store.read(&call.vault)?.ok_or(fault::NOT_FOUND)?;
        let item = Self::find(&vault, &call.item).ok_or(fault::NOT_FOUND)?;
        if !visible(item, behalf) {
            return Err(fault::NOT_OWNER);
        }
        let value = item.fields.get(&call.field).ok_or(fault::NO_FIELD)?;
        if value.len() > MAX_VALUE {
            return Err(fault::TOO_LARGE);
        }
        Ok(Revealed {
            value: SecretValue::new(value.clone()),
        })
    }

    fn save(&mut self, call: SaveArgs, behalf: Option<&str>) -> Result<Saved, Fault> {
        if !valid_name(&call.vault) {
            return Err(fault::BAD_NAME);
        }
        if call.title.trim().is_empty() {
            return Err(Fault::failed("a title is needed"));
        }
        if call
            .fields
            .values()
            .any(|value| value.expose().len() > MAX_VALUE)
        {
            return Err(fault::TOO_LARGE);
        }
        let store = self.store()?;
        let mut vault = store.read(&call.vault)?.unwrap_or_default();
        if vault.items.iter().any(|item| item.title == call.title) {
            return Err(fault::EXISTS);
        }
        if vault.items.len() >= MAX_ITEMS {
            return Err(Fault::failed("the vault holds as many items as it may"));
        }
        let now = vendetta_protocol::now_ms();
        let item = Item {
            id: new_id()?,
            title: call.title,
            owner: behalf.map(str::to_owned),
            fields: call
                .fields
                .into_iter()
                .map(|(name, value)| (name, value.into_inner()))
                .collect(),
            username: call.username,
            urls: call.urls,
            created_ms: now,
            updated_ms: now,
        };
        let shown = view(&call.vault, &item);
        vault.items.push(item);
        store.write(&call.vault, &vault)?;
        Ok(Saved {
            item: shown,
            note_missing: false,
        })
    }

    fn update(&mut self, call: UpdateArgs, behalf: Option<&str>) -> Result<Saved, Fault> {
        let Some(behalf) = behalf else {
            return Err(fault::UPDATE_ONLY_FOR_PLUGINS);
        };
        let store = self.store()?;
        let mut vault = store.read(&call.vault)?.ok_or(fault::NOT_FOUND)?;
        let item = vault
            .items
            .iter_mut()
            .find(|found| found.id == call.item)
            .ok_or(fault::NOT_FOUND)?;
        if item.owner.as_deref() != Some(behalf) {
            return Err(fault::UPDATE_ONLY_FOR_PLUGINS);
        }
        if call
            .fields
            .values()
            .any(|value| value.expose().len() > MAX_VALUE)
        {
            return Err(fault::TOO_LARGE);
        }
        for (name, value) in call.fields {
            item.fields.insert(name, value.into_inner());
        }
        item.updated_ms = vendetta_protocol::now_ms();
        let shown = view(&call.vault, item);
        store.write(&call.vault, &vault)?;
        Ok(Saved {
            item: shown,
            note_missing: false,
        })
    }
}

/// `dir`, made if missing, and 0700 whatever it was: it holds the key.
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Whether a call (on behalf of a plugin, or not) may see `item`: a plugin
/// sees its own and nothing else; every other call sees only the items no
/// plugin owns, so a plugin's tokens stay out of reach of the owner's agents.
fn visible(item: &Item, behalf: Option<&str>) -> bool {
    match behalf {
        Some(who) => item.owner.as_deref() == Some(who),
        None => item.owner.is_none(),
    }
}

fn view(vault: &str, item: &Item) -> vendetta_protocol::secrets::Item {
    vendetta_protocol::secrets::Item {
        id: item.id.clone(),
        vault: VaultName {
            id: vault.to_owned(),
            name: vault.to_owned(),
        },
        title: item.title.clone(),
        kind: "custom".into(),
        fields: item.fields.keys().cloned().collect(),
        username: item.username.clone(),
        urls: item.urls.clone(),
    }
}

fn new_id() -> Result<String, Fault> {
    let mut bytes = [0u8; 8];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| fault::STORE)?;
    Ok(format!(
        "li-{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}
