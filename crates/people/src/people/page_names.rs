//! Whose the pages kept in this host's pages folder are, from the sandboxes
//! and people there are ([`PageNames`]), and the names a new one may take: none
//! that begins another's pages.

use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, path::Path, sync::OnceLock};
use vendetta_protocol::{PageNames, PageOwner, check_new_page_name};

static WORKERS: OnceLock<fn() -> BTreeSet<String>> = OnceLock::new();

/// Sets how the other workers' names are read, whose pages may be kept here too.
pub fn install_workers(read: fn() -> BTreeSet<String>) {
    let _ = WORKERS.set(read);
}

/// The names pages here start with, as the worker's links know them now.
pub(crate) fn known() -> PageNames {
    let mut names = PageNames {
        workers: WORKERS.get().map(|read| read()).unwrap_or_default(),
        ..PageNames::default()
    };
    if let Some(links) = super::sandboxes::link::links() {
        names.sandboxes = links.names();
    }
    if let Some(peers) = super::peers::peers() {
        let people = peers.directory().people.into_iter();
        names.people = people
            .map(|person| (person.name, BTreeSet::new()))
            .collect();
    }
    names
}

/// The person and sandbox the page kept here as `name` is of.
pub fn whose(name: &str) -> (Option<String>, Option<String>) {
    match known().owner(name) {
        Some(owner) => (owner.person, Some(owner.sandbox)),
        None => (None, None),
    }
}

/// Refuses the page `inside` of the sandbox that `asked` is, when the name it
/// takes here is another's: a copy of it would take that one's place.
pub(crate) fn check_own(mut names: PageNames, asked: PageOwner, inside: &str) -> Result<()> {
    names.add(asked.clone());
    let kept = format!("{}{inside}", asked.prefix());
    match names.owner(&kept) {
        Some(owner) if owner == asked => Ok(()),
        Some(PageOwner { person, sandbox }) => {
            let whose = person.map_or(String::new(), |person| format!("{person}'s "));
            bail!(
                "page_taken: {kept} is a page of {whose}sandbox {sandbox} here; \
                 give this one a name without --"
            )
        }
        None if inside.is_empty() => bail!("No page {inside}"),
        None => bail!(
            "page_taken: {kept} is a page of another worker here; \
             give this one a name without ~"
        ),
    }
}

/// Refuses `name` for a new sandbox of the worker whose state is in `state`.
pub(crate) fn check_new_sandbox(state: &Path, name: &str) -> Result<()> {
    check_new_page_name(name).map_err(anyhow::Error::msg)?;
    let people = super::peers::identity::names(state).context("The people here")?;
    ensure!(
        !people.contains(name),
        "{name} is a person's name here: pick another, for example {name}-project"
    );
    Ok(())
}

/// Refuses `name` for a new person of the admin whose state is in `state`.
pub(crate) fn check_new_person(state: &Path, name: &str) -> Result<()> {
    check_new_page_name(name).map_err(anyhow::Error::msg)?;
    let taken = name == super::sandboxes::CHATS_SANDBOX
        || super::sandboxes::projects::read(state)?.contains_key(name);
    ensure!(
        !taken,
        "{name} is a sandbox's name here: pick another, for example {name}-2"
    );
    let registry = super::members::registry::Store::peek(state)?;
    for person in registry.instances.iter().filter(|it| it.name != name) {
        let theirs = super::person::state_directory(&super::person::root(state, &person.name));
        // Theirs may be unreadable while they are set up.
        let theirs = super::sandboxes::projects::read(&theirs).unwrap_or_default();
        ensure!(
            !theirs.contains_key(name),
            "{name} is the name of a sandbox of {}: pick another, for example {name}-2",
            person.name
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn owner(person: Option<&str>, sandbox: &str) -> PageOwner {
        PageOwner {
            person: person.map(str::to_owned),
            sandbox: sandbox.to_owned(),
        }
    }

    #[test]
    fn a_sandbox_hands_over_only_pages_that_are_its_own_here() {
        let mut names = PageNames::default();
        names.add(owner(None, "lab"));
        names.add(owner(None, "lab--x"));
        names.add(owner(None, "ana"));
        names.people.entry("ana".into()).or_default();
        names.workers.insert("lab--far".into());
        let ask = |asked: PageOwner, page: &str| check_own(names.clone(), asked, page);
        ask(owner(None, "lab"), "plan--b").unwrap();
        ask(owner(None, "lab--x"), "plan").unwrap();
        ask(owner(None, "ana"), "plan").unwrap();
        ask(owner(Some("ana"), "s"), "plan").unwrap();
        for (asked, page, whose) in [
            (owner(None, "lab"), "x--plan", "sandbox lab--x"),
            (owner(None, "ana"), "s--plan", "ana's sandbox s"),
            (owner(None, "lab"), "far~plan", "another worker"),
        ] {
            let refused = ask(asked, page).unwrap_err().to_string();
            assert!(refused.starts_with("page_taken: "), "{refused}");
            assert!(refused.contains(whose), "{refused}");
        }
    }

    #[test]
    fn a_new_sandbox_or_person_begins_no_pages_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let sandboxes = |state: &Path, name: &str| {
            super::super::sandboxes::projects::update(state, |projects| {
                *projects = serde_json::from_value(json!({
                    name: {"repo": "/srv/x", "origin": "existing", "created_ms": 0}
                }))?;
                Ok(())
            })
            .unwrap();
        };
        sandboxes(state, "lab");
        let registry = json!({"instances": [{
            "name": "ana", "port": 8744, "state": "ready", "created": "",
            "public_url": "wss://h.example:8744/v1"
        }]});
        std::fs::write(state.join("instances.json"), registry.to_string()).unwrap();
        let theirs =
            super::super::person::state_directory(&super::super::person::root(state, "ana"));
        std::fs::create_dir_all(&theirs).unwrap();
        sandboxes(&theirs, "shop");

        check_new_sandbox(state, "lab-x").unwrap();
        for (name, pick) in [("lab--x", "lab-x"), ("lab-", "lab"), ("ana", "ana-project")] {
            let refused = check_new_sandbox(state, name).unwrap_err().to_string();
            assert!(
                refused.ends_with(&format!("for example {pick}")),
                "{refused}"
            );
        }
        check_new_person(state, "bo-2").unwrap();
        for (name, pick) in [
            ("bo--s", "bo-s"),
            ("bo-", "bo"),
            ("lab", "lab-2"),
            ("shop", "shop-2"),
            ("chats", "chats-2"),
        ] {
            let refused = check_new_person(state, name).unwrap_err().to_string();
            assert!(
                refused.ends_with(&format!("for example {pick}")),
                "{refused}"
            );
        }
    }
}
