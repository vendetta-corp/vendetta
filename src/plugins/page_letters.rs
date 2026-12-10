//! Each plugin page's letter, which every client opens it by (the web's
//! Shift+letter, the chooser's `g` then the letter): given here once, from
//! the letter its plugin asks for or its title's, clear of the letters the
//! owner's web keys take, and kept in one map so a page keeps its letter on
//! every client, across restarts and pages coming and going.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use vendetta_kit::keymap::{NavEntry, Overrides, bound_letters, nav_letters};
use vendetta_protocol::rpc::ui::{ContributionList, PluginContribution};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    /// Each page's letter by `nav:PLUGIN/ID`, once given.
    #[serde(default)]
    letters: BTreeMap<String, String>,
    /// The bare letters the owner's web keys bind; their defaults' until a
    /// web client says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    taken: Option<BTreeSet<String>>,
}

vendetta_instance::instance_local! {
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
}

fn path() -> PathBuf {
    vendetta_protocol::state_directory().join("page-letters.json")
}

fn with<T>(change: impl FnOnce(&mut Kept) -> T) -> T {
    let mut kept = KEPT.lock().unwrap();
    let kept = kept.get_or_insert_with(|| {
        vendetta_protocol::load_json(&path(), 64 * 1024).unwrap_or_else(|error| {
            eprintln!("Page letters could not be read; given afresh: {error:#}");
            Kept::default()
        })
    });
    change(kept)
}

fn save(kept: &Kept) -> Result<()> {
    vendetta_protocol::write_private(&path(), &serde_json::to_vec(kept)?)
}

/// A nav contribution that opens a page, the home page aside: its letter's id.
fn page_id(contribution: &PluginContribution) -> Option<String> {
    let c = &contribution.contribution;
    (c.slot == "nav" && !c.home && c.on["page"].is_string())
        .then(|| format!("nav:{}/{}", contribution.plugin, c.id))
}

/// Gives each page in `list` its letter, keeping any new one.
pub(crate) fn give(list: &mut ContributionList) {
    with(|kept| {
        if apply(kept, list)
            && let Err(error) = save(kept)
        {
            eprintln!("Page letters could not be kept: {error:#}");
        }
    });
}

/// The letters the owner's web keys bind now: whether they changed, so
/// pages' letters are given again clear of them.
pub(crate) fn set_taken(taken: BTreeSet<String>) -> Result<bool> {
    with(|kept| {
        if !retake(kept, taken) {
            return Ok(false);
        }
        save(kept)?;
        Ok(true)
    })
}

/// [`give`] against `kept`: whether it gave a page a new letter.
fn apply(kept: &mut Kept, list: &mut ContributionList) -> bool {
    let entries: Vec<NavEntry> = list
        .contributions
        .iter()
        .filter_map(|contribution| {
            Some(NavEntry {
                id: page_id(contribution)?,
                title: contribution.contribution.label.clone(),
                key: contribution.contribution.key.clone(),
            })
        })
        .collect();
    let taken = kept
        .taken
        .clone()
        .unwrap_or_else(|| bound_letters(&Overrides::new(), false));
    let given = nav_letters(&entries, &taken, &kept.letters);
    let changed = given.iter().any(|(id, l)| kept.letters.get(id) != Some(l));
    kept.letters.extend(given.clone());
    for contribution in &mut list.contributions {
        if let Some(id) = page_id(contribution) {
            contribution.contribution.letter = given.get(&id).cloned();
        }
    }
    changed
}

/// [`set_taken`] against `kept`: whether it changed. A kept letter the
/// owner's keys now take is given again.
fn retake(kept: &mut Kept, taken: BTreeSet<String>) -> bool {
    let taken: BTreeSet<String> = taken
        .into_iter()
        .map(|l| l.to_lowercase())
        .filter(|l| l.len() == 1 && l.chars().all(|c| c.is_ascii_lowercase()))
        .collect();
    if kept.taken.as_ref() == Some(&taken) {
        return false;
    }
    kept.letters.retain(|_, letter| !taken.contains(letter));
    kept.taken = Some(taken);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(navs: &[Value]) -> ContributionList {
        ContributionList {
            version: 1,
            contributions: navs
                .iter()
                .map(|nav| serde_json::from_value(nav.clone()).unwrap())
                .collect(),
        }
    }

    fn letters(list: &ContributionList) -> BTreeMap<String, String> {
        list.contributions
            .iter()
            .filter_map(|c| Some((c.plugin.clone(), c.contribution.letter.clone()?)))
            .collect()
    }

    use serde_json::Value;

    #[test]
    fn pages_get_the_webs_letters_kept_across_pages_coming_and_going() {
        let pages = [
            json!({"plugin": "dashboard", "id": "board", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}}),
            json!({"plugin": "resources", "id": "resources", "slot": "nav", "label": "Resources", "key": "f", "on": {"page": "resources"}}),
            json!({"plugin": "forges", "id": "forges", "slot": "nav", "label": "Issues", "on": {"page": "forges"}}),
            json!({"plugin": "diff", "id": "changes", "slot": "nav", "label": "Changes", "on": {"page": "changes"}}),
            json!({"plugin": "apps", "id": "apps", "slot": "nav", "label": "Apps", "on": {"page": "apps"}}),
            json!({"plugin": "web", "id": "w", "slot": "nav", "label": "Elsewhere", "on": {"navigate": {"x": {}}}}),
        ];
        let mut kept = Kept::default();
        let mut all = list(&pages);
        assert!(apply(&mut kept, &mut all));
        // The web's default letters; the home page and a web route have none.
        let given = letters(&all);
        assert_eq!(
            given,
            BTreeMap::from([
                ("apps".into(), "j".into()),
                ("diff".into(), "g".into()),
                ("forges".into(), "i".into()),
                ("resources".into(), "f".into())
            ])
        );
        // Kept, a page's letter stays its own while another comes first.
        let mut more = pages.to_vec();
        more.insert(1, json!({"plugin": "aaa", "id": "graphs", "slot": "nav", "label": "Graphs", "on": {"page": "graphs"}}));
        let mut again = list(&more);
        assert!(apply(&mut kept, &mut again));
        let now = letters(&again);
        for (plugin, letter) in &given {
            assert_eq!(now.get(plugin), Some(letter), "{plugin}");
        }
        // Nothing new: nothing to keep.
        assert!(!apply(&mut kept, &mut list(&more)));
        // It reads back as it was kept.
        let read: Kept = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
        assert_eq!(read.letters, kept.letters);
    }

    #[test]
    fn a_letter_the_owners_keys_now_take_is_given_again() {
        let pages = [
            json!({"plugin": "diff", "id": "changes", "slot": "nav", "label": "Changes", "on": {"page": "changes"}}),
        ];
        let mut kept = Kept::default();
        let mut first = list(&pages);
        apply(&mut kept, &mut first);
        assert_eq!(letters(&first)["diff"], "g");
        let mut taken = bound_letters(&Overrides::new(), false);
        taken.insert("G".into());
        assert!(retake(&mut kept, taken.clone()));
        assert!(!retake(&mut kept, taken));
        let mut second = list(&pages);
        apply(&mut kept, &mut second);
        assert_ne!(letters(&second)["diff"], "g");
    }
}
