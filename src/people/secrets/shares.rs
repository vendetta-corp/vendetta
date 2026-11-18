//! What the admin shares of its vaults with each person:
//! `secrets/people.json` (0600) in the admin's state, a list per person of
//! `{vault, save}`, `vault` a `SCHEME://VAULT` (or `SCHEME://*`), `save`
//! whether their agents may save new items there. Read on every call a
//! person makes, so a change, unsharing above all, applies at once. Kept
//! apart from `instances.json`, whose lock an update holds for minutes.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{Vault, VaultSelector};

const FOLDER: &str = "secrets";
const FILE: &str = "people.json";
const LOCK: &str = "people.lock";
/// A change waits this long for another to finish.
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// One vault the admin shares with a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shared {
    pub(crate) vault: VaultSelector,
    /// Their agents may save new items there, the person approving.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) save: bool,
}

/// Each person's shared vaults, by name.
pub(crate) type People = BTreeMap<String, Vec<Shared>>;

fn folder(state: &Path) -> PathBuf {
    state.join(FOLDER)
}

/// Every person's shares; none when nothing was ever shared.
pub(crate) fn load(state: &Path) -> Result<People> {
    match std::fs::read(folder(state).join(FILE)) {
        Ok(raw) => serde_json::from_slice(&raw).context("Read secrets/people.json"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(People::new()),
        Err(error) => Err(error.into()),
    }
}

/// What the admin shares with `person`; nothing when it cannot be read.
pub(crate) fn of(state: &Path, person: &str) -> Vec<Shared> {
    load(state)
        .inspect_err(|error| eprintln!("Vaults shared with people: {error:#}"))
        .ok()
        .and_then(|mut people| people.remove(person))
        .unwrap_or_default()
}

/// Changes one person's shares under the file's lock; an empty list drops them.
pub(crate) fn change(
    state: &Path,
    person: &str,
    change: impl FnOnce(&mut Vec<Shared>) -> Result<()>,
) -> Result<()> {
    let folder = folder(state);
    vendetta_protocol::private_state_directory(&folder)?;
    let deadline = Instant::now() + LOCK_WAIT;
    let _lock = loop {
        if let Some(lock) = vendetta_protocol::lock_state_file(&folder, LOCK)? {
            break lock;
        }
        ensure!(
            Instant::now() < deadline,
            "Another change to the vaults shared with people is under way; try again"
        );
        thread::sleep(Duration::from_millis(50));
    };
    let mut people = load(state)?;
    let mut shares = people.remove(person).unwrap_or_default();
    change(&mut shares)?;
    if !shares.is_empty() {
        people.insert(person.to_owned(), shares);
    }
    crate::people::instances::setup::write_replacing(
        &folder.join(FILE),
        &format!("{}\n", serde_json::to_string_pretty(&people)?),
        0o600,
    )
}

/// Sets the vaults shared with a person, as `--secret-vaults` names them:
/// each one kept keeps whether it takes saves.
pub(crate) fn set_vaults(shares: &mut Vec<Shared>, vaults: &[VaultSelector]) {
    let mut set: Vec<Shared> = Vec::new();
    for vault in vaults {
        if set.iter().any(|shared| shared.vault == *vault) {
            continue;
        }
        let save = shares
            .iter()
            .any(|shared| shared.vault == *vault && shared.save);
        set.push(Shared {
            vault: vault.clone(),
            save,
        });
    }
    *shares = set;
}

/// Sets which shared vaults take saves, as `--secret-save-vaults` names them;
/// each must be shared.
pub(crate) fn set_saves(shares: &mut [Shared], vaults: &[VaultSelector]) -> Result<()> {
    for vault in vaults {
        ensure!(
            shares.iter().any(|shared| shared.vault == *vault),
            "{vault} is not shared with them; add it to --secret-vaults first"
        );
    }
    for shared in shares.iter_mut() {
        shared.save = vaults.contains(&shared.vault);
    }
    Ok(())
}

/// Shares one vault, or stops: the People screen's switches.
pub(crate) fn switch(shares: &mut Vec<Shared>, vault: &VaultSelector, on: bool, save: bool) {
    shares.retain(|shared| shared.vault != *vault);
    if on {
        shares.push(Shared {
            vault: vault.clone(),
            save,
        });
    }
}

/// Whether a selector names this vault of `scheme`, by name or id.
pub(crate) fn names(selector: &VaultSelector, scheme: &str, vault: &Vault) -> bool {
    selector.scheme == scheme
        && selector
            .vault
            .as_ref()
            .is_none_or(|name| *name == vault.name || *name == vault.id)
}

/// How a person may use one vault of the provider's: `None` when it is not
/// shared with them, else whether they may save into it.
pub(crate) fn access(shares: &[Shared], scheme: &str, vault: &Vault) -> Option<bool> {
    let mut found = None;
    for shared in shares
        .iter()
        .filter(|shared| names(&shared.vault, scheme, vault))
    {
        found = Some(found.unwrap_or(false) || shared.save);
    }
    found
}

/// The parsed list of a flag: comma-separated or repeated `SCHEME://VAULT`s;
/// `none` or an empty value for none.
pub(crate) fn parse_list(values: &[String]) -> Result<Vec<VaultSelector>> {
    values
        .iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "none")
        .map(VaultSelector::parse)
        .collect()
}

/// A person's shares as `instance list` prints them.
pub(crate) fn describe(shares: &[Shared]) -> String {
    if shares.is_empty() {
        return "none".into();
    }
    shares
        .iter()
        .map(|shared| {
            if shared.save {
                format!("{} (saves too)", shared.vault)
            } else {
                shared.vault.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selector(text: &str) -> VaultSelector {
        VaultSelector::parse(text).unwrap()
    }

    fn vault(id: &str, name: &str) -> Vault {
        Vault {
            id: id.into(),
            name: name.into(),
            writable: true,
        }
    }

    #[test]
    fn shares_are_kept_per_person_and_an_empty_list_drops_them() {
        let state = tempfile::tempdir().unwrap();
        assert!(load(state.path()).unwrap().is_empty());
        change(state.path(), "ana", |shares| {
            set_vaults(shares, &parse_list(&["pass://Team, pass://Drop".into()])?);
            set_saves(shares, &[selector("pass://Drop")])
        })
        .unwrap();
        change(state.path(), "bo", |shares| {
            set_vaults(shares, &[selector("pass://Team")]);
            Ok(())
        })
        .unwrap();
        let ana = of(state.path(), "ana");
        assert_eq!(describe(&ana), "pass://Team, pass://Drop (saves too)");
        let file = folder(state.path()).join(FILE);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Keeping a vault keeps its saves; one not shared cannot take saves.
        change(state.path(), "ana", |shares| {
            set_vaults(shares, &[selector("pass://Drop")]);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            describe(&of(state.path(), "ana")),
            "pass://Drop (saves too)"
        );
        let error = change(state.path(), "ana", |shares| {
            set_saves(shares, &[selector("pass://Team")])
        })
        .unwrap_err();
        assert!(error.to_string().contains("not shared"), "{error}");
        change(state.path(), "ana", |shares| {
            set_vaults(shares, &parse_list(&["none".into()])?);
            Ok(())
        })
        .unwrap();
        let people = load(state.path()).unwrap();
        assert_eq!(people.keys().collect::<Vec<_>>(), ["bo"]);
    }

    #[test]
    fn a_vault_is_shared_by_name_or_id_and_saves_only_where_said() {
        let shares = vec![
            Shared {
                vault: selector("pass://Team"),
                save: false,
            },
            Shared {
                vault: selector("pass://v-drop"),
                save: true,
            },
        ];
        assert_eq!(
            access(&shares, "pass", &vault("v-team", "Team")),
            Some(false)
        );
        assert_eq!(
            access(&shares, "pass", &vault("v-drop", "Drop")),
            Some(true)
        );
        assert_eq!(access(&shares, "pass", &vault("v-home", "Home")), None);
        assert_eq!(
            access(&shares, "op", &vault("v-team", "Team")),
            None,
            "another scheme"
        );
        let all = [Shared {
            vault: selector("pass://*"),
            save: false,
        }];
        assert_eq!(access(&all, "pass", &vault("v-home", "Home")), Some(false));
        let mut switched = shares.clone();
        switch(&mut switched, &selector("pass://Team"), true, true);
        assert_eq!(
            access(&switched, "pass", &vault("v-team", "Team")),
            Some(true)
        );
        switch(&mut switched, &selector("pass://Team"), false, false);
        assert_eq!(access(&switched, "pass", &vault("v-team", "Team")), None);
        assert!(parse_list(&["pass://a/b".into()]).is_err());
    }
}
