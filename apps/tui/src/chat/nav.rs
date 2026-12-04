//! The plugins' pages by letter, after `g` in Chats and on the Overview: the
//! letter the worker gives each page, the same on every client.
use serde_json::Value;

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

/// Each page's letter, as the worker gives it.
pub(crate) fn letters(contributions: &[Value]) -> Vec<NavLetter> {
    pages(contributions)
        .into_iter()
        .filter_map(|c| {
            Some(NavLetter {
                letter: c["letter"].as_str()?.chars().next()?.to_ascii_lowercase(),
                plugin: c["plugin"].as_str()?.to_owned(),
                page: c["on"]["page"].as_str()?.to_owned(),
                title: c["label"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

/// Help's rows for the pages: its letter, after `go`, the key that leads
/// to it, and its title.
pub(crate) fn help_rows(letters: &[NavLetter], go: &str) -> Vec<(String, String)> {
    letters
        .iter()
        .map(|nav| (format!("{go} {}", nav.letter), nav.title.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pages_take_the_workers_letters() {
        let contributions = vec![
            json!({"plugin": "dashboard", "id": "board", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}}),
            json!({"plugin": "resources", "id": "resources", "slot": "nav", "label": "Resources", "letter": "f", "on": {"page": "resources"}}),
            json!({"plugin": "forges", "id": "forges", "slot": "nav", "label": "Issues", "letter": "i", "on": {"page": "forges"}}),
            json!({"plugin": "diff", "id": "changes", "slot": "nav", "label": "Changes", "on": {"page": "changes"}}),
            json!({"plugin": "simple", "id": "s", "slot": "nav", "label": "Simple only", "letter": "s", "modes": ["simple"], "on": {"page": "s"}}),
            json!({"plugin": "web", "id": "w", "slot": "nav", "label": "Elsewhere", "on": {"navigate": {"x": {}}}}),
        ];
        let given: Vec<(String, char)> = letters(&contributions)
            .into_iter()
            .map(|n| (n.plugin, n.letter))
            .collect();
        // A page with no letter yet, Simple's, and a web route have none.
        assert_eq!(
            given,
            vec![("forges".into(), 'i'), ("resources".into(), 'f')]
        );
    }
}
