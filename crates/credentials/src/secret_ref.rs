//! A reference to a field of a password manager's item
//! (docs/dev/plans/secrets.md): `SCHEME://VAULT/ITEM[/FIELD]`. The scheme
//! names the provider plugin, which serves the `secrets-SCHEME` service; the
//! rest is that provider's to resolve. A reference names a secret, it never
//! holds one, so it may be shown and logged.

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The field a reference without one reads: a login's password, where a
/// token saved by an agent goes too.
pub const DEFAULT_FIELD: &str = "password";
const MAX_SCHEME: usize = 16;
const MAX_SEGMENT: usize = 256;
const MAX_REFERENCE: usize = 1024;

/// `SCHEME://VAULT/ITEM[/FIELD]`, each part percent-decoded. VAULT and ITEM
/// are names or the provider's ids; a provider refuses a name that matches
/// more than one rather than taking the first.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SecretRef {
    scheme: String,
    vault: String,
    item: String,
    field: Option<String>,
}

impl SecretRef {
    pub fn new(scheme: &str, vault: &str, item: &str, field: Option<&str>) -> Result<Self> {
        ensure!(valid_scheme(scheme), "Invalid secret provider scheme");
        for segment in [Some(vault), Some(item), field].into_iter().flatten() {
            check_segment(segment)?;
        }
        let reference = Self {
            scheme: scheme.to_owned(),
            vault: vault.to_owned(),
            item: item.to_owned(),
            field: field.map(str::to_owned),
        };
        ensure!(
            reference.to_string().len() <= MAX_REFERENCE,
            "Secret reference is too long"
        );
        Ok(reference)
    }

    pub fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= MAX_REFERENCE, "Secret reference is too long");
        let Some((scheme, path)) = text.split_once("://") else {
            bail!("A secret reference is SCHEME://VAULT/ITEM[/FIELD]");
        };
        let segments: Vec<&str> = path.split('/').collect();
        let (vault, item, field) = match segments.as_slice() {
            [vault, item] => (*vault, *item, None),
            [vault, item, field] => (*vault, *item, Some(*field)),
            _ => bail!("A secret reference is SCHEME://VAULT/ITEM[/FIELD]"),
        };
        let field = field.map(decode).transpose()?;
        Self::new(scheme, &decode(vault)?, &decode(item)?, field.as_deref())
    }

    /// The provider: its plugin serves `secrets-SCHEME`.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn vault(&self) -> &str {
        &self.vault
    }

    pub fn item(&self) -> &str {
        &self.item
    }

    /// The field as written, if any.
    pub fn field(&self) -> Option<&str> {
        self.field.as_deref()
    }

    /// The field this reference reads: as written, else [`DEFAULT_FIELD`].
    pub fn field_or_default(&self) -> &str {
        self.field.as_deref().unwrap_or(DEFAULT_FIELD)
    }

    /// The same item with no field: what an allow entry names to cover all
    /// of an item's fields.
    pub fn item_ref(&self) -> Self {
        Self {
            field: None,
            ..self.clone()
        }
    }

    /// The service its provider plugin serves.
    pub fn service(&self) -> String {
        service_for(&self.scheme)
    }
}

/// `secrets-SCHEME`, the service a provider of `scheme` serves.
pub fn service_for(scheme: &str) -> String {
    format!("secrets-{scheme}")
}

/// A lowercase letter, then lowercase letters, digits, or `-`, at most 16
/// bytes, so `secrets-SCHEME` is a valid service name.
pub fn valid_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    scheme.len() <= MAX_SCHEME
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn check_segment(segment: &str) -> Result<()> {
    ensure!(
        !segment.is_empty() && segment.len() <= MAX_SEGMENT,
        "A secret reference's vault, item, and field are 1 to 256 bytes"
    );
    ensure!(
        !segment.chars().any(char::is_control),
        "A secret reference holds no control characters"
    );
    Ok(())
}

fn decode(segment: &str) -> Result<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes
                .get(index + 1..index + 3)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            let Some(byte) = hex else {
                bail!("Invalid percent escape in secret reference");
            };
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| anyhow::anyhow!("Secret reference is not UTF-8"))
}

fn encode(segment: &str, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    for character in segment.chars() {
        match character {
            '%' => out.write_str("%25")?,
            '/' => out.write_str("%2F")?,
            other => write!(out, "{other}")?,
        }
    }
    Ok(())
}

/// On the wire, the reference's text.
impl schemars::JsonSchema for SecretRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SecretRef".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "A password manager item's field: SCHEME://VAULT/ITEM[/FIELD]."
        })
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}://", self.scheme)?;
        encode(&self.vault, out)?;
        out.write_str("/")?;
        encode(&self.item, out)?;
        if let Some(field) = &self.field {
            out.write_str("/")?;
            encode(field, out)?;
        }
        Ok(())
    }
}

impl TryFrom<String> for SecretRef {
    type Error = anyhow::Error;

    fn try_from(text: String) -> Result<Self> {
        Self::parse(&text)
    }
}

impl From<SecretRef> for String {
    fn from(reference: SecretRef) -> Self {
        reference.to_string()
    }
}

/// `{ secret = "SCHEME://VAULT/ITEM[/FIELD]" }`: a config value read from a
/// password manager through the worker. Phase 1 makes it a [`crate::TokenSource`]
/// form; until then it is the config shape alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSource {
    pub secret: SecretRef,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_round_trip() {
        let reference = SecretRef::parse("pass://Agents/GitHub PAT/password").unwrap();
        assert_eq!(reference.scheme(), "pass");
        assert_eq!(reference.vault(), "Agents");
        assert_eq!(reference.item(), "GitHub PAT");
        assert_eq!(reference.field(), Some("password"));
        assert_eq!(reference.service(), "secrets-pass");
        assert_eq!(reference.to_string(), "pass://Agents/GitHub PAT/password");

        let item = SecretRef::parse("pass://Agents/Telegram bot").unwrap();
        assert_eq!(item.field(), None);
        assert_eq!(item.field_or_default(), DEFAULT_FIELD);
        assert_eq!(reference.item_ref().to_string(), "pass://Agents/GitHub PAT");
    }

    #[test]
    fn escapes_slashes_and_percents() {
        let reference = SecretRef::new("pass", "Work/Dev", "100% token", Some("api key")).unwrap();
        let text = reference.to_string();
        assert_eq!(text, "pass://Work%2FDev/100%25 token/api key");
        assert_eq!(SecretRef::parse(&text).unwrap(), reference);
    }

    #[test]
    fn rejects_malformed_references() {
        for text in [
            "",
            "Agents/item",
            "pass:/Agents/item",
            "pass://Agents",
            "pass://Agents/item/field/extra",
            "pass:///item",
            "pass://Agents//field",
            "pass://Agents/item/",
            "Pass://Agents/item",
            "1pass://Agents/item",
            "pass_x://Agents/item",
            "averyveryverylongscheme://Agents/item",
            "pass://Agents/it%2",
            "pass://Agents/it%zzem",
            "pass://Agents/it%ffem",
            "pass://Agents/it\nem",
            "pass://Agents/it%0Aem",
        ] {
            assert!(SecretRef::parse(text).is_err(), "{text:?} parsed");
        }
        let long = format!("pass://Agents/{}", "x".repeat(257));
        assert!(SecretRef::parse(&long).is_err());
    }

    #[test]
    fn serializes_as_its_text() {
        let reference = SecretRef::parse("op://Private/Stripe/secret key").unwrap();
        let json = serde_json::to_string(&reference).unwrap();
        assert_eq!(json, r#""op://Private/Stripe/secret key""#);
        assert_eq!(serde_json::from_str::<SecretRef>(&json).unwrap(), reference);
        assert!(serde_json::from_str::<SecretRef>(r#""not a reference""#).is_err());
    }

    #[test]
    fn config_form_is_a_table_with_secret_alone() {
        #[derive(Deserialize)]
        struct Table {
            token: SecretSource,
        }
        let table: Table =
            toml::from_str(r#"token = { secret = "pass://Vendetta/Telegram bot/password" }"#)
                .unwrap();
        assert_eq!(
            table.token.secret.to_string(),
            "pass://Vendetta/Telegram bot/password"
        );
        for text in [
            r#"token = { secret = "pass://Vendetta/Telegram bot", env = "TOKEN" }"#,
            r#"token = { secret = "Telegram bot" }"#,
            r#"token = { secret = 3 }"#,
        ] {
            assert!(toml::from_str::<Table>(text).is_err(), "{text}");
        }
    }
}
