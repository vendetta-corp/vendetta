//! Passwords between people (docs/protocol.md, "Machines and people"): the
//! sharing store gives a person or project vaults and items (`Given`, from
//! `sharing::resolve`); a person's worker with no provider plugin of its own
//! for a scheme uses the admin's over their link (`person`), and the admin's
//! worker answers only for what the store gives, auditing each use with the
//! person's name (`admin`). The person's own
//! worker keeps the policy, the cards, the grants, and its audit: they
//! approve their own agents. The admin's provider session never leaves it.
//! `seam` is where this meets the worker's secrets core.

pub(crate) mod admin;
pub(crate) mod person;
pub(crate) mod seam;

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use vendetta_secrets::{Context, Given, target_of};

/// The admin's link methods for a person's calls on its provider; each but
/// `status` names the scheme, and the provider method's own arguments.
pub(crate) const STATUS: &str = "admin_secret_status";
pub(crate) const SEARCH: &str = "admin_secret_search";
pub(crate) const DESCRIBE: &str = "admin_secret_describe";
pub(crate) const REVEAL: &str = "admin_secret_reveal";
pub(crate) const SAVE: &str = "admin_secret_save";
pub(crate) const METHODS: [&str; 5] = [STATUS, SEARCH, DESCRIBE, REVEAL, SAVE];

/// A link call's parts: the scheme, the context, the container project the
/// asking agent runs in, and the provider method's own arguments, which
/// deserialize strictly on their own.
pub(crate) struct Call {
    pub(crate) scheme: String,
    pub(crate) context: Context,
    pub(crate) project: Option<String>,
    pub(crate) args: Value,
}

impl Call {
    pub(crate) fn wire(
        scheme: Option<&str>,
        context: Option<&Context>,
        project: Option<&str>,
        args: Value,
    ) -> Result<Value> {
        let Value::Object(mut map) = args else {
            anyhow::bail!("A provider call's arguments are an object");
        };
        if let Some(scheme) = scheme {
            map.insert("scheme".into(), scheme.into());
        }
        if let Some(context) = context {
            map.insert("context".into(), serde_json::to_value(context)?);
        }
        if let Some(project) = project {
            map.insert("project".into(), project.into());
        }
        Ok(Value::Object(map))
    }

    /// The project a call names, if any; refused when it is no project name.
    pub(crate) fn project(map: &mut serde_json::Map<String, Value>) -> Result<Option<String>> {
        match map.remove("project") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(project)) => {
                ensure!(
                    vendetta_protocol::valid_machine_name(&project),
                    "secrets_denied: not a project's name"
                );
                Ok(Some(project))
            }
            Some(_) => anyhow::bail!("secrets_denied: not a project's name"),
        }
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
        let project = Self::project(&mut map)?;
        Ok(Self {
            scheme,
            context,
            project,
            args: Value::Object(map),
        })
    }
}

/// What `target` gets now; nothing while the store cannot be read.
pub(crate) fn given_of(target: &crate::people::sharing::To) -> Given {
    given_from(
        crate::people::sharing::resolve(target)
            .unwrap_or_default()
            .into_iter()
            .map(|resolved| resolved.what),
    )
}

/// What an agent of this worker's gets beside the policy: the store's
/// entries for the container project it runs in; none for any other.
pub(crate) fn given_for_agent(agent: &vendetta_protocol::secrets::AgentRef) -> Given {
    match target_of(agent) {
        Some(name) => given_of(&crate::people::sharing::To::Project { owner: None, name }),
        None => Given::default(),
    }
}

/// The vaults and items among the store's entries.
pub(crate) fn given_from(whats: impl IntoIterator<Item = crate::people::sharing::What>) -> Given {
    use crate::people::sharing::What;
    let mut given = Given::default();
    for what in whats {
        match what {
            What::Vault { scheme, vault } => given.give_vault(scheme, vault),
            What::Item {
                scheme,
                vault,
                item,
            } => given.give_item(scheme, vault, item),
            _ => {}
        }
    }
    given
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
    use vendetta_protocol::secrets::{Actor, GrantedBy};

    #[test]
    fn a_call_carries_its_scheme_and_context_beside_the_providers_arguments() {
        let context = Context {
            actor: Some(Actor::Owner),
            granted: Some(GrantedBy::Owner),
            program: Some("gh".into()),
        };
        let wire = Call::wire(
            Some("pass"),
            Some(&context),
            Some("pinebox"),
            json!({"vault": "v", "item": "i", "field": "password", "reason": "r"}),
        )
        .unwrap();
        let call = Call::parse(wire).unwrap();
        assert_eq!(call.scheme, "pass");
        assert_eq!(call.context, context);
        assert_eq!(call.project.as_deref(), Some("pinebox"));
        assert!(Call::parse(json!({"scheme": "pass", "project": "../x"})).is_err());
        let args: vendetta_protocol::secrets::RevealArgs =
            serde_json::from_value(call.args).unwrap();
        assert_eq!(args.item, "i");
        assert!(Call::parse(json!({"scheme": "PASS!"})).is_err());
        assert!(Call::parse(json!({})).is_err());
        assert_eq!(clean(" a\nb\u{7}c ", 2), "ab");
    }

    #[test]
    fn a_vault_entry_gives_the_vault_and_an_item_entry_that_item_alone() {
        use crate::people::sharing::What;
        let given = given_from([
            What::Vault {
                scheme: "pass".into(),
                vault: "v-team".into(),
            },
            What::Item {
                scheme: "pass".into(),
                vault: "v-home".into(),
                item: "i-wifi".into(),
            },
            What::Claude(None),
        ]);
        assert_eq!(given.schemes(), ["pass"]);
        assert_eq!(given.vault("pass", "v-team"), Some(true));
        assert_eq!(given.vault("pass", "v-home"), Some(false));
        assert_eq!(given.vault("pass", "v-other"), None);
        assert!(given.item("pass", "v-team", "anything"));
        assert!(given.item("pass", "v-home", "i-wifi"));
        assert!(!given.item("pass", "v-home", "i-bank"));
        assert!(!given.item("op", "v-team", "x"));
    }
}
