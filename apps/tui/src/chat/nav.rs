//! The plugins' pages by letter, in Chats and the preview's chat, and on
//! the Overview after `g`, as the apps' sidebar gives each its letter (the
//! kit's `nav_letters`): the letter its plugin asks for when free, else one
//! of its title's. A letter a Chats key takes is never given, so a page's
//! letter can differ from the web's; help says so. Kept once given, in the
//! chooser's remembered choices.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use vendetta_kit::keymap::{NavEntry, Overrides, bound_letters, nav_letters};

/// A plugin page and its letter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NavLetter {
    pub letter: char,
    pub plugin: String,
    pub page: String,
    pub title: String,
    /// The web client's letter for it, when a key here holds that one.
    pub web: Option<char>,
}

/// The `nav` pages Advanced shows, by `order`, the home page aside: the
/// Overview is its own key.
fn pages(contributions: &[Value]) -> Vec<&Value> {
    let mut navs: Vec<&Value> = contributions
        .iter()
        .filter(|c| c["slot"] == "nav")
        .filter(|c| {
            c["modes"]
                .as_array()
                .is_none_or(|modes| modes.iter().any(|mode| mode == "advanced"))
        })
        .collect();
    let text = |c: &Value, key: &str| c[key].as_str().unwrap_or_default().to_owned();
    navs.sort_by(|a, b| {
        let order = |c: &Value| c["order"].as_i64().unwrap_or_default();
        order(a)
            .cmp(&order(b))
            .then_with(|| text(a, "id").cmp(&text(b, "id")))
            .then_with(|| text(a, "plugin").cmp(&text(b, "plugin")))
    });
    let home = navs
        .iter()
        .position(|c| c["home"] == true && c["on"]["page"].is_string());
    navs.into_iter()
        .enumerate()
        .filter(|(index, c)| Some(*index) != home && c["on"]["page"].is_string())
        .map(|(_, c)| c)
        .collect()
}

/// Each page's letter, and the letters given so far to keep.
pub(crate) fn letters(
    contributions: &[Value],
    taken: &BTreeSet<String>,
    kept: &BTreeMap<String, String>,
) -> (Vec<NavLetter>, BTreeMap<String, String>) {
    let pages = pages(contributions);
    let id = |c: &Value| {
        format!(
            "nav:{}/{}",
            c["plugin"].as_str().unwrap_or_default(),
            c["id"].as_str().unwrap_or_default()
        )
    };
    let entries: Vec<NavEntry> = pages
        .iter()
        .map(|c| NavEntry {
            id: id(c),
            title: c["label"].as_str().unwrap_or_default().to_owned(),
            key: c["key"].as_str().map(str::to_owned),
        })
        .collect();
    let given = nav_letters(&entries, taken, kept);
    // The web's, from its default keys: its kept letters live in its
    // browser, so none of the chooser's apply.
    let web = nav_letters(
        &entries,
        &bound_letters(&Overrides::new(), false),
        &BTreeMap::new(),
    );
    let out = pages
        .iter()
        .filter_map(|c| {
            let letter = given.get(&id(c))?.chars().next()?.to_ascii_lowercase();
            let web = web
                .get(&id(c))
                .and_then(|l| l.chars().next())
                .filter(|l| *l != letter && taken.contains(&l.to_string()));
            Some(NavLetter {
                web,
                letter,
                plugin: c["plugin"].as_str()?.to_owned(),
                page: c["on"]["page"].as_str()?.to_owned(),
                title: c["label"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect();
    let mut keep = kept.clone();
    keep.extend(given);
    (out, keep)
}

/// What each letter a Chats key takes does, for help to name.
pub(crate) fn holders(keys: &super::keymap::ChatKeys) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (_, label, bound) in keys.help() {
        for key in bound {
            out.entry(key).or_insert_with(|| label.clone());
        }
    }
    out
}

/// Help's rows for the pages: its letter, and its title, with the web's
/// letter where a key here holds it and what that key does.
pub(crate) fn help_rows(
    letters: &[NavLetter],
    holders: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    letters
        .iter()
        .map(|nav| {
            let title = match nav.web {
                Some(web) => {
                    let holder = holders
                        .get(&web.to_string())
                        .map_or("another key".to_owned(), |h| format!("“{h}”"));
                    format!("{} (web: {web}, which {holder} takes here)", nav.title)
                }
                None => nav.title.clone(),
            };
            (nav.letter.to_string(), title)
        })
        .collect()
}

/// The page letters given so far, as the chooser remembers them.
pub(crate) fn remembered() -> BTreeMap<String, String> {
    serde_json::from_value(crate::ui::remembered_value("nav_letters")).unwrap_or_default()
}

/// Keeps the page letters given so far.
pub(crate) fn remember(keep: &BTreeMap<String, String>) {
    crate::ui::remember_value("nav_letters", serde_json::json!(keep));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pages_take_their_plugins_letter_or_their_titles_never_a_taken_one() {
        let contributions = vec![
            json!({"plugin": "dashboard", "id": "board", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}}),
            json!({"plugin": "resources", "id": "res", "slot": "nav", "label": "Resources", "key": "F", "on": {"page": "resources"}}),
            json!({"plugin": "forges", "id": "forges", "slot": "nav", "label": "Forges", "on": {"page": "forges"}}),
            json!({"plugin": "simple", "id": "s", "slot": "nav", "label": "Simple only", "modes": ["simple"], "on": {"page": "s"}}),
            json!({"plugin": "web", "id": "w", "slot": "nav", "label": "Elsewhere", "on": {"navigate": {"x": {}}}}),
        ];
        let taken: BTreeSet<String> = ["f", "o"].map(str::to_owned).into();
        let (given, keep) = letters(&contributions, &taken, &BTreeMap::new());
        let by_plugin: BTreeMap<&str, char> = given
            .iter()
            .map(|n| (n.plugin.as_str(), n.letter))
            .collect();
        // The home page is the Overview's; Simple's and a web route have none.
        assert_eq!(by_plugin.len(), 2, "{given:?}");
        assert!(!["f", "o"].contains(&by_plugin["resources"].to_string().as_str()));
        assert!(!["f", "o"].contains(&by_plugin["forges"].to_string().as_str()));
        assert_ne!(by_plugin["resources"], by_plugin["forges"]);
        // Kept, a letter stays its page's while another page arrives.
        let mut more = contributions.clone();
        more.push(json!({"plugin": "apps", "id": "apps", "slot": "nav", "label": "Apps", "on": {"page": "apps"}}));
        let (again, _) = letters(&more, &taken, &keep);
        for nav in &given {
            assert!(again.contains(nav), "{nav:?} in {again:?}");
        }
    }
}
