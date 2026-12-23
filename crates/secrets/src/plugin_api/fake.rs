//! An in-memory provider that keeps owners as `local-secrets` does, for tests.

use super::*;
use std::sync::Mutex;
use vendetta_protocol::secrets::{Item, VaultName};

/// An item's owner and fields.
pub(crate) type Entry = (Option<String>, BTreeMap<String, String>);

/// An in-memory provider that keeps owners, as `local-secrets` does.
#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) plain: bool,
    /// Saves, then answers what no save answers.
    pub(crate) garbled: bool,
    /// (vault, title) -> (owner, fields)
    pub(crate) items: Mutex<BTreeMap<(String, String), Entry>>,
}

impl Provide for Fake {
    fn provider(&self, scheme: &str) -> Provider {
        match (scheme, self.plain) {
            ("local", false) => Provider::Owning,
            ("local" | "pass", _) => Provider::Plain,
            _ => Provider::None,
        }
    }
    fn call(
        &self,
        _: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        _: &AtomicBool,
    ) -> Result<Value> {
        let mut items = self.items.lock().unwrap();
        let item = |vault: &str, title: &str| Item {
            id: title.into(),
            vault: VaultName {
                id: vault.into(),
                name: vault.into(),
            },
            title: title.into(),
            kind: "custom".into(),
            fields: Vec::new(),
            username: None,
            urls: Vec::new(),
        };
        match method {
            "describe" => {
                let call: DescribeArgs = serde_json::from_value(args)?;
                let key = (
                    call.reference.vault().to_owned(),
                    call.reference.item().to_owned(),
                );
                // As `local-secrets`: an owned item shows to its plugin alone,
                // an unowned one to calls on no plugin's behalf.
                items
                    .get(&key)
                    .filter(|entry| entry.0.as_deref() == on_behalf)
                    .ok_or_else(|| coded(ErrorCode::NotFound, ""))?;
                Ok(
                    json!({"item": item(&key.0, &key.1), "field": call.reference.field_or_default()}),
                )
            }
            "save" => {
                let call: SaveArgs = serde_json::from_value(args)?;
                let key = (call.vault.clone(), call.title.clone());
                if items.contains_key(&key) {
                    return Err(coded(ErrorCode::Exists, ""));
                }
                let fields = call
                    .fields
                    .iter()
                    .map(|(k, v)| (k.clone(), v.expose().to_owned()))
                    .collect();
                items.insert(key, (on_behalf.map(str::to_owned), fields));
                if self.garbled {
                    return Ok(json!("saved"));
                }
                Ok(json!({"item": item(&call.vault, &call.title)}))
            }
            "update" => {
                let call: UpdateArgs = serde_json::from_value(args)?;
                let entry = items
                    .get_mut(&(call.vault.clone(), call.item.clone()))
                    .unwrap();
                if on_behalf.is_none() || entry.0.as_deref() != on_behalf {
                    return Err(coded(ErrorCode::Denied, ""));
                }
                for (k, v) in call.fields {
                    entry.1.insert(k, v.expose().to_owned());
                }
                Ok(json!({"item": item(&call.vault, &call.item)}))
            }
            "reveal" => {
                let call: RevealArgs = serde_json::from_value(args)?;
                let entry = &items[&(call.vault, call.item)];
                if on_behalf.is_some() && entry.0.as_deref() != on_behalf {
                    return Err(coded(ErrorCode::Denied, ""));
                }
                Ok(json!({"value": entry.1[&call.field]}))
            }
            _ => unreachable!(),
        }
    }
}
