//! The named role each agent took at its create (`create_agent {role}`),
//! kept as teams and mutes are: by conversation key, the process key until
//! the provider names one, until its conversation is deleted.
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use vendetta_agents::agents::kept::Store;

/// The most agents with a named role the store holds.
const LIMIT: usize = 4096;

pub type Assigned = BTreeMap<String, String>;

vendetta_instance::instance_local! {
    static ROLES: Store<Assigned> = Store::new(
        "workflow-roles.json",
        "workflow-roles.lock",
        "workflow roles",
    );
}

/// The named role of the agent with these keys, if it took one.
pub fn of(conversation: &str, process: &str) -> Option<String> {
    let roles = ROLES.current();
    [conversation, process]
        .into_iter()
        .filter(|key| !key.is_empty())
        .find_map(|key| roles.get(key).cloned())
}

/// Gives the agent `key` the named role `role`.
pub fn set(key: &str, role: &str) -> Result<()> {
    ensure!(!key.is_empty(), "An agent's role needs its key");
    ROLES.update(|roles| {
        roles.insert(key.to_owned(), role.to_owned());
        ensure!(roles.len() <= LIMIT, "Too many agents with a workflow role");
        Ok(())
    })
}

/// Moves each `(process, conversation)` pair's role to its conversation key.
pub fn rename(pairs: &[(String, String)]) {
    if !pairs
        .iter()
        .any(|(from, _)| ROLES.current().contains_key(from))
    {
        return;
    }
    let _ = ROLES.update(|roles| {
        for (from, to) in pairs {
            if from != to
                && let Some(role) = roles.remove(from)
            {
                roles.insert(to.clone(), role);
            }
        }
        Ok(())
    });
}

/// Drops the roles of every key `gone` names.
pub fn forget(gone: impl Fn(&str) -> bool) {
    if !ROLES.current().keys().any(|key| gone(key)) {
        return;
    }
    let _ = ROLES.update(|roles| {
        roles.retain(|key, _| !gone(key));
        Ok(())
    });
}
