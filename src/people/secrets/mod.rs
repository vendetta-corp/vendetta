//! Secrets between people (docs/protocol.md, "Machines and people"): the
//! admin shares vaults with a person (`shares`); a person's worker with no
//! provider plugin of its own for a scheme uses the admin's over their link
//! (`person`), and the admin's worker answers only for what it shares,
//! auditing each use with the person's name (`admin`). The person's own
//! worker keeps the policy, the cards, the grants, and its audit: they
//! approve their own agents. The admin's provider session never leaves it.
//! `seam` is where this meets the worker's secrets core.

pub(crate) mod admin;
pub(crate) mod person;
pub(crate) mod seam;
pub(crate) mod shares;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vendetta_protocol::secrets::{Actor, GrantedBy};

/// The admin's link methods for a person's calls on its provider; each but
/// `status` names the scheme, and the provider method's own arguments.
pub(crate) const STATUS: &str = "admin_secret_status";
pub(crate) const SEARCH: &str = "admin_secret_search";
pub(crate) const DESCRIBE: &str = "admin_secret_describe";
pub(crate) const REVEAL: &str = "admin_secret_reveal";
pub(crate) const SAVE: &str = "admin_secret_save";
pub(crate) const METHODS: [&str; 5] = [STATUS, SEARCH, DESCRIBE, REVEAL, SAVE];

/// What a person's worker says of a reveal or save, for the admin's audit:
/// their word, shown as theirs, never trusted further.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Context {
    /// Who asked on their side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<Actor>,
    /// What let it through there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) granted: Option<GrantedBy>,
    /// The program `exec` runs, its file name alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) program: Option<String>,
}

/// A link call's parts: the scheme, the context, and the provider method's
/// own arguments, which deserialize strictly on their own.
pub(crate) struct Call {
    pub(crate) scheme: String,
    pub(crate) context: Context,
    pub(crate) args: Value,
}

impl Call {
    pub(crate) fn wire(scheme: &str, context: Option<&Context>, args: Value) -> Result<Value> {
        let Value::Object(mut map) = args else {
            anyhow::bail!("A provider call's arguments are an object");
        };
        map.insert("scheme".into(), scheme.into());
        if let Some(context) = context {
            map.insert("context".into(), serde_json::to_value(context)?);
        }
        Ok(Value::Object(map))
    }

    pub(crate) fn parse(params: Value) -> Result<Self> {
        let Value::Object(mut map) = params else {
            anyhow::bail!("A call's arguments are an object");
        };
        let scheme = map
            .remove("scheme")
            .and_then(|scheme| scheme.as_str().map(str::to_owned))
            .context("Which scheme")?;
        ensure!(
            vendetta_protocol::secrets::valid_scheme(&scheme),
            "Invalid secret provider scheme"
        );
        let context = match map.remove("context") {
            Some(context) => serde_json::from_value(context)?,
            None => Context::default(),
        };
        Ok(Self {
            scheme,
            context,
            args: Value::Object(map),
        })
    }
}

/// Text of the other side's, bounded and on one line.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text: String = text.trim().chars().take(max).collect();
    text.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_carries_its_scheme_and_context_beside_the_providers_arguments() {
        let context = Context {
            actor: Some(Actor::Owner),
            granted: Some(GrantedBy::Owner),
            program: Some("gh".into()),
        };
        let wire = Call::wire(
            "pass",
            Some(&context),
            json!({"vault": "v", "item": "i", "field": "password", "reason": "r"}),
        )
        .unwrap();
        let call = Call::parse(wire).unwrap();
        assert_eq!(call.scheme, "pass");
        assert_eq!(call.context, context);
        let args: vendetta_protocol::secrets::RevealArgs =
            serde_json::from_value(call.args).unwrap();
        assert_eq!(args.item, "i");
        assert!(Call::parse(json!({"scheme": "PASS!"})).is_err());
        assert!(Call::parse(json!({})).is_err());
        assert_eq!(clean(" a\nb\u{7}c ", 2), "ab");
    }
}
