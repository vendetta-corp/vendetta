//! The names a target's gateway gives its tools: a tool keeps its own name,
//! and only on a clash is it prefixed by its upstream (and its worker, for
//! another gateway's). A name once given to a tool for a target sticks while
//! the tool stays allowed there: a later clash prefixes the newcomer, never
//! the tool already named, so nothing is renamed under a running session.
use crate::share::inventory::hex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Claude takes tool names of at most this many characters.
pub const MAX: usize = 64;

/// One allowed tool: its upstream's key, its own name there, and the prefix
/// it takes on a clash (`UPSTREAM`, or `WORKER__UPSTREAM`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wanted {
    pub upstream: String,
    pub tool: String,
    pub prefix: String,
}

/// What each name a target sees stands for: `(upstream, tool)`.
pub type Names = BTreeMap<String, (String, String)>;

/// `text` as a tool name: letters, digits, `_` and `-`, at most [`MAX`],
/// a cut one ending in a digest of the whole.
pub fn clean(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = if cleaned.is_empty() {
        "tool".to_owned()
    } else {
        cleaned
    };
    if cleaned.len() <= MAX {
        return cleaned;
    }
    let digest = hex(&Sha256::digest(text.as_bytes()));
    format!("{}_{}", &cleaned[..MAX - 9], &digest[..8])
}

/// The names for `wanted`, keeping every name in `before` whose tool is
/// still wanted.
pub fn assign(before: &Names, wanted: &[Wanted]) -> Names {
    let wanted_keys: BTreeSet<(String, String)> = wanted
        .iter()
        .map(|w| (w.upstream.clone(), w.tool.clone()))
        .collect();
    let mut names: Names = before
        .iter()
        .filter(|(_, key)| wanted_keys.contains(key))
        .map(|(name, key)| (name.clone(), key.clone()))
        .collect();
    let named: BTreeSet<(String, String)> = names.values().cloned().collect();
    let mut newcomers: Vec<&Wanted> = wanted
        .iter()
        .filter(|w| !named.contains(&(w.upstream.clone(), w.tool.clone())))
        .collect();
    newcomers.sort();
    newcomers.dedup_by(|a, b| a.upstream == b.upstream && a.tool == b.tool);
    // A plain name two newcomers want is a clash for both.
    let mut plain_count: BTreeMap<String, usize> = BTreeMap::new();
    for w in &newcomers {
        *plain_count.entry(clean(&w.tool)).or_default() += 1;
    }
    for w in newcomers {
        let plain = clean(&w.tool);
        let mut name = if names.contains_key(&plain) || plain_count[&plain] > 1 {
            clean(&format!("{}__{}", w.prefix, w.tool))
        } else {
            plain
        };
        let mut n = 2;
        while names.contains_key(&name) {
            name = clean(&format!("{}__{}_{n}", w.prefix, w.tool));
            n += 1;
        }
        names.insert(name, (w.upstream.clone(), w.tool.clone()));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(upstream: &str, tool: &str) -> Wanted {
        Wanted {
            upstream: upstream.into(),
            tool: tool.into(),
            prefix: upstream.into(),
        }
    }

    #[test]
    fn a_tool_keeps_its_name_and_only_a_clash_is_prefixed() {
        let first = assign(&Names::new(), &[w("a", "search"), w("a", "get")]);
        assert_eq!(first["search"], ("a".into(), "search".into()));
        // A newcomer of the same name is prefixed; the first keeps its name.
        let second = assign(&first, &[w("a", "search"), w("a", "get"), w("b", "search")]);
        assert_eq!(second["search"], ("a".into(), "search".into()));
        assert_eq!(second["b__search"], ("b".into(), "search".into()));
        // Two newcomers clashing at once both take their prefix.
        let both = assign(&Names::new(), &[w("a", "x"), w("b", "x")]);
        assert!(both.contains_key("a__x") && both.contains_key("b__x") && !both.contains_key("x"));
        // Once the first goes, the newcomer keeps its prefixed name.
        let third = assign(&second, &[w("b", "search")]);
        assert_eq!(third.keys().collect::<Vec<_>>(), vec!["b__search"]);
        // And a tool unpicked and picked again with no clash is plain again.
        let fourth = assign(&Names::new(), &[w("b", "search")]);
        assert!(fourth.contains_key("search"));
    }

    #[test]
    fn names_are_what_claude_takes() {
        assert_eq!(clean("plane.workitem list"), "plane_workitem_list");
        let long = "x".repeat(100);
        let cut = clean(&long);
        assert_eq!(cut.len(), MAX);
        assert_ne!(cut, clean(&"x".repeat(101)));
        let names = assign(&Names::new(), &[w("a", &long), w("b", &long)]);
        assert_eq!(names.len(), 2);
        assert!(names.keys().all(|name| name.len() <= MAX));
    }
}
