//! Who asks a provider, and what an agent sees of the providers' vaults:
//! the policy's `agent_vaults`; what the sharing store gives the container
//! project it runs in (docs/dev/plans/sharing.md, "Passwords"), whole vaults
//! or single items; and on a person's worker, everything the admin's
//! provider lists for it, which the admin's side has already bounded.

use super::{Who, actor_of, policy};
use crate::people::secrets::{Context, Given, person, target_of};
use vendetta_protocol::secrets::{GrantedBy, Policy, VaultName};

/// Who asks a provider: what the admin's audit takes (`context`), and the
/// container project the asking agent runs in, which the admin answers for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Asker {
    pub(crate) context: Context,
    pub(crate) project: Option<String>,
}

impl Asker {
    pub(crate) fn of(who: &Who) -> Self {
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
        }
    }

    /// As [`Asker::of`], with what let a reveal or save through.
    pub(crate) fn granted(mut self, granted: Option<GrantedBy>, program: Option<String>) -> Self {
        self.context.granted = granted;
        self.context.program = program;
        self
    }

    /// Whether the admin's provider stands in for `scheme` for this asker:
    /// on a person's worker, for a scheme none of its own plugins serves.
    pub(crate) fn admin_serves(&self, scheme: &str) -> bool {
        person::admin_serves(scheme, self.project.as_deref())
    }

    /// The schemes the admin's provider serves for this asker.
    pub(crate) fn admin_schemes(&self) -> Vec<String> {
        person::admin_schemes(self.project.as_deref())
    }
}

/// What one caller sees without a card.
pub(crate) struct Sight<'a> {
    policy: &'a Policy,
    given: Given,
    admin: Vec<String>,
}

impl<'a> Sight<'a> {
    pub(crate) fn of(policy: &'a Policy, who: &Who) -> Self {
        let given = match who {
            Who::Agent(agent) => Given::for_agent(agent),
            _ => Given::default(),
        };
        Self {
            policy,
            given,
            admin: Asker::of(who).admin_schemes(),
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
    use crate::people::sharing::What;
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
        let given = Given::from([
            What::Vault {
                scheme: "pass".into(),
                vault: "v-team".into(),
            },
            What::Item {
                scheme: "pass".into(),
                vault: "v-home".into(),
                item: "i-wifi".into(),
            },
        ]);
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
