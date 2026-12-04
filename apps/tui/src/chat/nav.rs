//! The plugins' pages by letter, after `g` in Chats and on the Overview: the
//! web's letters (the kit's `nav_letters` over the web's default keys), the
//! letter its plugin asks for when free, else one of its title's. Kept once
//! given, in the chooser's remembered choices.
use serde_json::Value;
use std::collections::BTreeMap;
use vendetta_kit::keymap::{NavEntry, Overrides, bound_letters, nav_letters};

/// A plugin page and its letter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NavLetter {
    pub letter: char,
    pub plugin: String,
    pub page: String,
    pub title: String,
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

/// Each page's letter, as the web gives it, and the letters given so far to keep.
pub(crate) fn letters(
    contributions: &[Value],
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
    let given = nav_letters(&entries, &bound_letters(&Overrides::new(), false), kept);
    let out = pages
        .iter()
        .filter_map(|c| {
            let letter = given.get(&id(c))?.chars().next()?.to_ascii_lowercase();
            Some(NavLetter {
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

/// Help's rows for the pages: its letter, after `go`, the key that leads
/// to it, and its title.
pub(crate) fn help_rows(letters: &[NavLetter], go: &str) -> Vec<(String, String)> {
    letters
        .iter()
        .map(|nav| (format!("{go} {}", nav.letter), nav.title.clone()))
        .collect()
}

/// The page letters given so far, as the chooser remembers them.
pub(crate) fn remembered() -> BTreeMap<String, String> {
    serde_json::from_value(crate::ui::remembered_value("page_letters")).unwrap_or_default()
}

/// Keeps the page letters given so far.
pub(crate) fn remember(keep: &BTreeMap<String, String>) {
    crate::ui::remember_value("page_letters", serde_json::json!(keep));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pages_take_the_webs_letters() {
        let contributions = vec![
            json!({"plugin": "dashboard", "id": "board", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}}),
            json!({"plugin": "resources", "id": "resources", "slot": "nav", "label": "Resources", "key": "f", "on": {"page": "resources"}}),
            json!({"plugin": "forges", "id": "forges", "slot": "nav", "label": "Issues", "on": {"page": "forges"}}),
            json!({"plugin": "diff", "id": "changes", "slot": "nav", "label": "Changes", "on": {"page": "changes"}}),
            json!({"plugin": "apps", "id": "apps", "slot": "nav", "label": "Apps", "on": {"page": "apps"}}),
            json!({"plugin": "simple", "id": "s", "slot": "nav", "label": "Simple only", "modes": ["simple"], "on": {"page": "s"}}),
            json!({"plugin": "web", "id": "w", "slot": "nav", "label": "Elsewhere", "on": {"navigate": {"x": {}}}}),
        ];
        let (given, keep) = letters(&contributions, &BTreeMap::new());
        let by_plugin: BTreeMap<&str, char> = given
            .iter()
            .map(|n| (n.plugin.as_str(), n.letter))
            .collect();
        // The web's Shift+F, Shift+I, Shift+G, Shift+J; the home page is the
        // Overview's, and Simple's and a web route have none.
        assert_eq!(
            by_plugin,
            BTreeMap::from([
                ("apps", 'j'),
                ("diff", 'g'),
                ("forges", 'i'),
                ("resources", 'f')
            ])
        );
        // Kept, a letter stays its page's while another page arrives.
        let mut more = contributions.clone();
        more.push(json!({"plugin": "aaa", "id": "graphs", "slot": "nav", "label": "Graphs", "on": {"page": "graphs"}}));
        let (again, _) = letters(&more, &keep);
        for nav in &given {
            assert!(again.contains(nav), "{nav:?} in {again:?}");
        }
    }
}
