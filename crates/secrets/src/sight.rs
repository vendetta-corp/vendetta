//! Who asks a provider, and what an agent sees of the providers' vaults:
//! the policy's `agent_vaults`; what the sharing store gives the container
//! project it runs in (docs/dev/plans/sharing.md, "Passwords"), whole vaults
//! or single items; and on a person's worker, everything the admin's
//! provider lists for it, which the admin's side has already bounded.

use super::{Providers, Who, actor_of, policy};
use serde::{Deserialize, Serialize};
use vendetta_protocol::secrets::{Actor, AgentRef, GrantedBy, Policy, VaultName};

/// What a person's worker says of a reveal or save, for the admin's audit:
/// their word, shown as theirs, never trusted further.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    /// Who asked on their side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
    /// What let it through there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<GrantedBy>,
    /// The program `exec` runs, its file name alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// What the sharing store gives a target of the admin's passwords, by the
/// provider's ids: whole vaults, and single items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Given {
    vaults: Vec<(String, String)>,
    items: Vec<(String, String, String)>,
}

impl Given {
    /// Gives a vault whole.
    pub fn give_vault(&mut self, scheme: String, vault: String) {
        self.vaults.push((scheme, vault));
    }

    /// Gives one item.
    pub fn give_item(&mut self, scheme: String, vault: String, item: String) {
        self.items.push((scheme, vault, item));
    }

    /// Each scheme it has a vault or item of.
    pub fn schemes(&self) -> Vec<String> {
        let mut schemes: Vec<String> = self
            .vaults
            .iter()
            .map(|(scheme, _)| scheme.clone())
            .chain(self.items.iter().map(|(scheme, _, _)| scheme.clone()))
            .collect();
        schemes.sort();
        schemes.dedup();
        schemes
    }

    /// Whether a vault shows: `Some(true)` given whole, `Some(false)` for
    /// some of its items alone.
    pub fn vault(&self, scheme: &str, vault: &str) -> Option<bool> {
        if self.vaults.iter().any(|(s, v)| s == scheme && v == vault) {
            Some(true)
        } else {
            self.items
                .iter()
                .any(|(s, v, _)| s == scheme && v == vault)
                .then_some(false)
        }
    }

    /// Whether an item is given, whole vault or itself.
    pub fn item(&self, scheme: &str, vault: &str, item: &str) -> bool {
        self.vault(scheme, vault) == Some(true)
            || self
                .items
                .iter()
                .any(|(s, v, i)| s == scheme && v == vault && i == item)
    }
}

/// The sandbox project an agent runs in, which the store's `project:`
/// entries name: its sandbox's; none for an agent outside every container.
pub fn target_of(agent: &AgentRef) -> Option<String> {
    agent
        .sandbox
        .clone()
        .filter(|sandbox| vendetta_protocol::valid_sandbox_name(sandbox))
}

/// Who asks a provider: what the admin's audit takes (`context`), and the
/// sandbox project the asking agent runs in, which the admin answers for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asker {
    pub context: Context,
    pub project: Option<String>,
    /// A background read, as the Secrets page's: it starts no provider that
    /// runs on demand, nor keeps one running.
    pub quiet: bool,
}

impl Asker {
    pub fn of(who: &Who) -> Self {
        Self {
            context: Context {
                actor: Some(actor_of(who)),
                granted: None,
                program: None,
            },
            project: match who {
                Who::Agent(agent) => target_of(agent),
                _ => None,
            },
            quiet: false,
        }
    }

    /// As [`Asker::of`], with what let a reveal or save through.
    pub(crate) fn granted(mut self, granted: Option<GrantedBy>, program: Option<String>) -> Self {
        self.context.granted = granted;
        self.context.program = program;
        self
    }
}

/// What one caller sees without a card.
pub(crate) struct Sight<'a> {
    policy: &'a Policy,
    given: Given,
    admin: Vec<String>,
}

impl<'a> Sight<'a> {
    pub(crate) fn of(policy: &'a Policy, who: &Who, providers: &dyn Providers) -> Self {
        let given = match who {
            Who::Agent(agent) => providers.given(agent),
            _ => Given::default(),
        };
        Self {
            policy,
            given,
            admin: providers.admin_schemes(Asker::of(who).project.as_deref()),
        }
    }

    /// The policy alone, as for an agent the store gives nothing.
    #[cfg(test)]
    pub(crate) fn policy(policy: &'a Policy) -> Self {
        Self {
            policy,
            given: Given::default(),
            admin: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with(policy: &'a Policy, given: Given) -> Self {
        Self {
            policy,
            given,
            admin: Vec::new(),
        }
    }

    fn admins(&self, scheme: &str) -> bool {
        self.admin.iter().any(|served| served == scheme)
    }

    /// Whether anything of `scheme` shows.
    pub(crate) fn any(&self, scheme: &str) -> bool {
        self.policy
            .agent_vaults
            .iter()
            .any(|selector| selector.scheme == scheme)
            || self.given.schemes().iter().any(|given| given == scheme)
            || self.admins(scheme)
    }

    /// Whether a vault shows, whole or for some of its items.
    pub(crate) fn vault(&self, scheme: &str, vault: &VaultName) -> bool {
        policy::agent_sees(self.policy, scheme, vault)
            || self.given.vault(scheme, &vault.id).is_some()
            || self.admins(scheme)
    }

    /// Whether a vault shows whole, as a save into it needs.
    pub(crate) fn whole(&self, scheme: &str, vault: &VaultName) -> bool {
        policy::agent_sees(self.policy, scheme, vault)
            || self.given.vault(scheme, &vault.id) == Some(true)
            || self.admins(scheme)
    }

    /// Whether one item shows.
    pub(crate) fn item(&self, scheme: &str, vault: &VaultName, item: &str) -> bool {
        policy::agent_sees(self.policy, scheme, vault)
            || self.given.item(scheme, &vault.id, item)
            || self.admins(scheme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::secrets::VaultSelector;

    fn name(id: &str, name: &str) -> VaultName {
        VaultName {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn the_store_adds_to_the_policy_a_vault_whole_or_an_item_alone() {
        let policy = Policy {
            agent_vaults: vec![VaultSelector::parse("pass://Agents").unwrap()],
            ..Policy::default()
        };
        let mut given = Given::default();
        given.give_vault("pass".into(), "v-team".into());
        given.give_item("pass".into(), "v-home".into(), "i-wifi".into());
        let sight = Sight::with(&policy, given);
        assert!(sight.any("pass") && !sight.any("op"));
        assert!(sight.whole("pass", &name("v-agents", "Agents")));
        assert!(sight.whole("pass", &name("v-team", "Team")));
        assert!(sight.vault("pass", &name("v-home", "Home")));
        assert!(
            !sight.whole("pass", &name("v-home", "Home")),
            "an item's vault takes no save"
        );
        assert!(sight.item("pass", &name("v-home", "Home"), "i-wifi"));
        assert!(!sight.item("pass", &name("v-home", "Home"), "i-bank"));
        assert!(!sight.vault("pass", &name("v-bank", "Bank")));
        let plain = Sight::policy(&policy);
        assert!(!plain.vault("pass", &name("v-team", "Team")));
    }
}
