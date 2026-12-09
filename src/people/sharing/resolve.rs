//! The resolver (docs/dev/plans/sharing.md, "The resolver"): what a person
//! or a sandbox project gets, from Everyone's entries, then its owner
//! person's, then its own, each item with every source it came from. The
//! proxies, Voice, secrets, and the overview read it; nothing else decides
//! what a person or project gets.

use super::store::{Store, To, What};
use anyhow::Result;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    Everyone,
    Person,
    Project,
}

/// One item a target gets, and where from, widest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub(crate) what: What,
    pub(crate) sources: Vec<Source>,
}

/// Whether `target` can take `what` at all: a project has no apps (no
/// Voice), and the admin's own projects and agents always have the admin's
/// Claude and Git, so neither is listed for them, but for Claude's source.
/// The admin's own agents always have the Codex and Antigravity logins
/// too; everyone else only by a grant (#341).
pub(crate) fn takes(target: &To, what: &What) -> bool {
    match target {
        To::Everyone | To::Person(_) => true,
        To::Host => matches!(
            what,
            What::Skill(_) | What::Mcp(_) | What::Tool { .. } | What::Claude(Some(_))
        ),
        To::Project { owner, .. } => match what {
            What::Voice => false,
            What::Claude(Some(_)) => true,
            What::Claude(None) | What::Git => owner.is_some(),
            _ => true,
        },
    }
}

/// What `target` gets from `store`. For `everyone`, Everyone's own entries.
pub(crate) fn resolve_in(store: &Store, target: &To) -> Vec<Resolved> {
    // The host's agents take only their own entries.
    let mut levels: Vec<(Source, To)> = if *target == To::Host {
        vec![(Source::Project, To::Host)]
    } else {
        vec![(Source::Everyone, To::Everyone)]
    };
    match target {
        To::Everyone | To::Host => {}
        To::Person(name) => levels.push((Source::Person, To::Person(name.clone()))),
        To::Project { owner, .. } => {
            if let Some(owner) = owner {
                levels.push((Source::Person, To::Person(owner.clone())));
            }
            levels.push((Source::Project, target.clone()));
        }
    }
    let mut resolved: Vec<Resolved> = Vec::new();
    for (source, level) in &levels {
        for what in store.on(level) {
            if !takes(target, what) {
                continue;
            }
            // Your own projects' Claude source is their own, never Everyone's.
            if matches!(what, What::Claude(_))
                && matches!(target, To::Project { owner: None, .. })
                && *source != Source::Project
            {
                continue;
            }
            match resolved.iter_mut().find(|item| item.what.same(what)) {
                Some(item) => {
                    if !item.sources.contains(source) {
                        item.sources.push(*source);
                    }
                    // Claude's source: the narrowest level that names one.
                    if let What::Claude(Some(_)) = what {
                        item.what = what.clone();
                    }
                }
                None => resolved.push(Resolved {
                    what: what.clone(),
                    sources: vec![*source],
                }),
            }
        }
    }
    resolved.sort_by(|a, b| {
        a.what
            .rank()
            .cmp(&b.what.rank())
            .then_with(|| a.what.to_string().cmp(&b.what.to_string()))
    });
    resolved
}

/// What `target` gets now, from the admin's store.
pub(crate) fn resolve(target: &To) -> Result<Vec<Resolved>> {
    let store = super::store::read(&super::admin_state())?;
    Ok(resolve_in(&store, target))
}

/// Whether `target` gets `what` now (Claude from any source).
pub(crate) fn gets(target: &To, what: &What) -> bool {
    resolve(target).is_ok_and(|items| items.iter().any(|item| item.what.same(what)))
}

/// The source `target`'s Claude names, if any level of it does.
pub(crate) fn claude_source(items: &[Resolved]) -> Option<super::store::Login> {
    items.iter().find_map(|item| match item.what {
        What::Claude(source) => source,
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::store::Entry;
    use super::*;

    fn store(entries: &[(&str, &str)]) -> Store {
        let mut store = Store::default();
        for (to, what) in entries {
            store.add(Entry::parse(to, what).unwrap());
        }
        store
    }

    fn listed(store: &Store, to: &str) -> Vec<(String, Vec<Source>)> {
        resolve_in(store, &To::parse(to).unwrap())
            .into_iter()
            .map(|item| (item.what.to_string(), item.sources))
            .collect()
    }

    #[test]
    fn a_persons_project_gets_everyone_then_the_person_then_its_own() {
        let store = store(&[
            ("project:ana/pinebox", "mcp:gateway"),
            ("person:ana", "skill:humanizer"),
            ("everyone", "skill:writing-plans"),
            ("person:ana", "claude"),
            ("person:ana", "voice"),
            ("everyone", "skill:humanizer"),
            ("project:ana/pinebox", "skill:humanizer"),
            ("person:bo", "git"),
        ]);
        use Source::*;
        assert_eq!(
            listed(&store, "project:ana/pinebox"),
            [
                ("claude".into(), vec![Person]),
                ("skill:humanizer".into(), vec![Everyone, Person, Project]),
                ("skill:writing-plans".into(), vec![Everyone]),
                ("mcp:gateway".into(), vec![Project]),
            ]
        );
        // The person: Everyone's and theirs, Voice included, never a project's.
        assert_eq!(
            listed(&store, "person:ana"),
            [
                ("claude".into(), vec![Person]),
                ("voice".into(), vec![Person]),
                ("skill:humanizer".into(), vec![Everyone, Person]),
                ("skill:writing-plans".into(), vec![Everyone]),
            ]
        );
        // Another of theirs gets nothing of pinebox'.
        assert!(
            !listed(&store, "project:ana/groceries")
                .iter()
                .any(|(what, _)| what == "mcp:gateway")
        );
    }

    #[test]
    fn the_admins_project_gets_everyone_and_its_own_never_a_persons() {
        let store = store(&[
            ("everyone", "skill:a"),
            ("everyone", "claude"),
            ("everyone", "voice"),
            ("person:ana", "skill:b"),
            ("project:vendetta", "mcp:gateway"),
            ("project:vendetta", "vault:pass://v1"),
        ]);
        use Source::*;
        assert_eq!(
            listed(&store, "project:vendetta"),
            [
                ("skill:a".into(), vec![Everyone]),
                ("mcp:gateway".into(), vec![Project]),
                ("vault:pass://v1".into(), vec![Project]),
            ]
        );
        assert_eq!(
            listed(&store, "everyone"),
            [
                ("claude".into(), vec![Everyone]),
                ("voice".into(), vec![Everyone]),
                ("skill:a".into(), vec![Everyone]),
            ]
        );
    }

    #[test]
    fn codex_and_google_are_grants_of_their_own() {
        let store = store(&[
            ("person:ana", "claude"),
            ("person:ana", "codex"),
            ("project:ana/pinebox", "agy"),
            ("project:vendetta", "codex"),
            ("person:bo", "claude"),
        ]);
        use Source::*;
        assert_eq!(
            listed(&store, "project:ana/pinebox"),
            [
                ("claude".into(), vec![Person]),
                ("codex".into(), vec![Person]),
                ("agy".into(), vec![Project]),
            ]
        );
        // Claude alone gives neither.
        assert_eq!(
            listed(&store, "person:bo"),
            [("claude".into(), vec![Person])]
        );
        // The admin's own projects take them by a grant too; their own agents always have them.
        assert_eq!(
            listed(&store, "project:vendetta"),
            [("codex".into(), vec![Project])]
        );
        assert!(!takes(&To::Host, &What::Codex) && !takes(&To::Host, &What::Agy));
    }

    #[test]
    fn claudes_source_is_the_narrowest_named_and_your_own_take_only_theirs() {
        use super::super::store::Login;
        let store = store(&[
            ("everyone", "claude@coordinator"),
            ("person:ana", "claude"),
            ("project:ana/pinebox", "claude@own"),
            ("project:groceries", "claude@own"),
            ("host", "claude@coordinator"),
        ]);
        let source = |to: &str| claude_source(&resolve_in(&store, &To::parse(to).unwrap()));
        // A plain entry keeps the wider source; a named one wins.
        assert_eq!(source("person:ana"), Some(Login::Coordinator));
        assert_eq!(source("project:ana/pinebox"), Some(Login::Own));
        assert_eq!(
            listed(&store, "project:ana/pinebox")[0],
            (
                "claude@own".into(),
                vec![Source::Everyone, Source::Person, Source::Project]
            )
        );
        // Your own projects and agents: their own entry only, never Everyone's.
        assert_eq!(source("project:groceries"), Some(Login::Own));
        assert_eq!(source("project:garden"), None);
        assert_eq!(source("host"), Some(Login::Coordinator));
        assert!(takes(&To::Host, &What::Claude(Some(Login::Own))));
        assert!(!takes(&To::Host, &What::Claude(None)));
    }
}
