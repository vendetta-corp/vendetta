//! The secrets this plugin reads and keeps through its host (the worker or
//! coordinator that supervises it): header references the owner confirmed,
//! and the tokens `mcp login` saves. The host's plugin-secret methods are the
//! only way to a value; no value is kept here, logged or put in an error.

use std::collections::BTreeMap;

/// Why a call did not answer; the words name no value.
#[derive(Debug, PartialEq, Eq)]
pub enum VaultError {
    /// The reference was declared but the owner has not confirmed it:
    /// `vendetta secret confirm`.
    NeedsConfirm,
    /// No provider serves it here, or it cannot do what was asked.
    Unavailable(String),
    /// No such item or field, or it is not this plugin's to read.
    NotFound(String),
    /// A save named a title the vault holds already: update it.
    Exists,
    Failed(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsConfirm => {
                out.write_str("its secret reference is not confirmed: `vendetta secret confirm`")
            }
            Self::Unavailable(words) => write!(out, "secrets unavailable: {words}"),
            Self::NotFound(words) => write!(out, "secret not found: {words}"),
            Self::Exists => out.write_str("the vault holds that title already"),
            Self::Failed(words) => out.write_str(words),
        }
    }
}

impl std::error::Error for VaultError {}

/// The host's plugin-secret methods (`plugin_secret_read`, `_save`, `_update`,
/// `_references`), as a plugin calls them.
pub trait Vault: Send + Sync {
    /// The value `reference` names: an item this plugin saved, or one it
    /// declared that the owner confirmed.
    fn resolve(&self, reference: &str) -> Result<String, VaultError>;
    /// A new item `title` in `vault` (`SCHEME://VAULT`); its reference.
    fn save(
        &self,
        vault: &str,
        title: &str,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<String, VaultError>;
    /// Replaces (or adds) `fields` of an item this plugin saved.
    fn update(
        &self,
        reference: &str,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<(), VaultError>;
    /// Every reference this plugin reads that it did not save, replacing what
    /// it declared before: `(reference, owner)`.
    fn declare(&self, references: &[(String, String)]) -> Result<(), VaultError>;
}

/// The host's own: this plugin's side of plugin secrets.
pub struct Hosted(vendetta_secrets::client::Client);

impl Hosted {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self(vendetta_secrets::client::Client::from_env("library")?))
    }
}

fn parse(reference: &str) -> Result<vendetta_credentials::SecretRef, VaultError> {
    vendetta_credentials::SecretRef::parse(reference)
        .map_err(|error| VaultError::Failed(format!("{error}")))
}

impl From<vendetta_secrets::client::ResolveError> for VaultError {
    fn from(error: vendetta_secrets::client::ResolveError) -> Self {
        use vendetta_secrets::client::ResolveError as E;
        match error {
            E::NeedsConfirm => Self::NeedsConfirm,
            E::Unavailable(words) => Self::Unavailable(words),
            E::NotFound(words) => Self::NotFound(words),
            E::Exists => Self::Exists,
            E::Failed(words) => Self::Failed(words),
        }
    }
}

impl Vault for Hosted {
    fn resolve(&self, reference: &str) -> Result<String, VaultError> {
        Ok(self.0.resolve(&parse(reference)?)?)
    }

    fn save(
        &self,
        vault: &str,
        title: &str,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<String, VaultError> {
        Ok(self.0.save(vault, title, fields, reason)?.to_string())
    }

    fn update(
        &self,
        reference: &str,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<(), VaultError> {
        Ok(self.0.update(&parse(reference)?, fields, reason)?)
    }

    fn declare(&self, references: &[(String, String)]) -> Result<(), VaultError> {
        let references = references
            .iter()
            .map(|(reference, owner)| {
                Ok(vendetta_protocol::secrets::PluginReference {
                    reference: parse(reference)?,
                    owner: owner.clone(),
                })
            })
            .collect::<Result<Vec<_>, VaultError>>()?;
        Ok(self.0.declare(&references)?)
    }
}

/// A vault in memory, for tests.
#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Fake {
        /// `SCHEME://VAULT/ITEM/FIELD` → value.
        pub items: Mutex<BTreeMap<String, String>>,
        /// References the owner did not confirm yet.
        pub pending: Mutex<Vec<String>>,
        pub declared: Mutex<Vec<(String, String)>>,
    }

    impl Fake {
        pub fn put(&self, reference: &str, value: &str) {
            self.items
                .lock()
                .unwrap()
                .insert(reference.to_owned(), value.to_owned());
        }
    }

    impl Vault for Fake {
        fn resolve(&self, reference: &str) -> Result<String, VaultError> {
            if self.pending.lock().unwrap().iter().any(|r| r == reference) {
                return Err(VaultError::NeedsConfirm);
            }
            self.items
                .lock()
                .unwrap()
                .get(reference)
                .cloned()
                .ok_or_else(|| VaultError::NotFound(reference.to_owned()))
        }

        fn save(
            &self,
            vault: &str,
            title: &str,
            fields: &BTreeMap<String, String>,
            _reason: &str,
        ) -> Result<String, VaultError> {
            let base = format!("{vault}/{title}");
            let mut items = self.items.lock().unwrap();
            if items.keys().any(|key| key.starts_with(&format!("{base}/"))) {
                return Err(VaultError::Exists);
            }
            for (field, value) in fields {
                items.insert(format!("{base}/{field}"), value.clone());
            }
            Ok(base)
        }

        fn update(
            &self,
            reference: &str,
            fields: &BTreeMap<String, String>,
            _reason: &str,
        ) -> Result<(), VaultError> {
            let mut items = self.items.lock().unwrap();
            for (field, value) in fields {
                items.insert(format!("{reference}/{field}"), value.clone());
            }
            Ok(())
        }

        fn declare(&self, references: &[(String, String)]) -> Result<(), VaultError> {
            *self.declared.lock().unwrap() = references.to_vec();
            Ok(())
        }
    }
}
