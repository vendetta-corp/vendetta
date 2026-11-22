//! How a team shows on an agent's row: `[Manager]` before a manager's name,
//! and `↳ <manager>` after a member's wherever it is not drawn beneath its
//! manager. The name gives way before either tag does.
use std::collections::{HashMap, HashSet};
use unicode_width::UnicodeWidthStr;

/// The tag before a manager's name.
pub const MANAGER_TAG: &str = "[Manager]";
/// The name keeps this many cells, when it has them, before the manager tag
/// gives way to its glyph.
const NAME_KEEPS: usize = 6;

/// Cells `text` takes in a terminal.
pub fn width(text: &str) -> usize {
    text.width()
}

/// `text` in `cells`, ending in `…` when cut.
pub fn head(text: &str, cells: usize) -> String {
    if width(text) <= cells {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = width(ch.encode_utf8(&mut [0; 4]));
        if used + w + 1 > cells {
            break;
        }
        used += w;
        out.push(ch);
    }
    if cells > 0 {
        out.push('…');
    }
    out
}

pub use vendetta_kit::team::{NAME_LIMIT, manager_name};

/// The member tag naming its managers, as the kit words it; none for none.
pub fn managers_tag(managers: &[String]) -> Option<String> {
    (!managers.is_empty()).then(|| {
        format!(
            "↳ {}",
            vendetta_kit::team::member_names(managers, false, NAME_LIMIT)
        )
    })
}

/// The mark of a member drawn beneath one manager naming its others.
pub fn others_tag(others: &[String]) -> Option<String> {
    (!others.is_empty()).then(|| {
        format!(
            "↳ {}",
            vendetta_kit::team::member_names(others, true, NAME_LIMIT)
        )
    })
}

/// Who manages whom, by conversation key, as the worker lists its agents
/// and their history.
#[derive(Clone, Debug, Default)]
pub struct Roster {
    managers: HashSet<String>,
    managed_by: HashMap<String, Vec<String>>,
    names: HashMap<String, String>,
}

impl Roster {
    /// One listed conversation: whether it manages, its managers oldest
    /// first, and its name as this surface shows it. The first name given
    /// for a conversation stays: list live agents before history.
    pub fn add(&mut self, key: &str, manager: bool, managers: &[String], name: &str) {
        if key.is_empty() {
            return;
        }
        if manager {
            self.managers.insert(key.to_owned());
        }
        let managers: Vec<String> = managers
            .iter()
            .filter(|key| !key.is_empty())
            .cloned()
            .collect();
        if !managers.is_empty() {
            self.managed_by.insert(key.to_owned(), managers);
        }
        if let Some(name) = manager_name(name) {
            self.names.entry(key.to_owned()).or_insert(name);
        }
    }

    /// From `list_agents` or `list_history` entries.
    pub fn listed<'a>(entries: impl IntoIterator<Item = &'a serde_json::Value>) -> Self {
        let mut roster = Self::default();
        for entry in entries {
            roster.add_value(entry);
        }
        roster
    }

    /// One `list_agents` or `list_history` entry.
    pub fn add_value(&mut self, entry: &serde_json::Value) {
        let title = entry["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .or(entry["tab"].as_str())
            .unwrap_or_default();
        let managers: Vec<String> = entry["managers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect();
        self.add(
            entry["conversation_key"].as_str().unwrap_or_default(),
            entry["manager"] == true,
            &managers,
            title,
        );
    }

    pub fn is_manager(&self, key: &str) -> bool {
        self.managers.contains(key)
    }

    /// The managers of the member `key`, oldest first.
    pub fn managers_of(&self, key: &str) -> &[String] {
        self.managed_by.get(key).map_or(&[], Vec::as_slice)
    }

    /// The member tag of `key`, naming each of its managers listed here:
    /// none when it is in no team or none of them is.
    pub fn member_tag(&self, key: &str) -> Option<String> {
        let names: Vec<String> = self
            .managers_of(key)
            .iter()
            .filter_map(|manager| self.names.get(manager).cloned())
            .collect();
        managers_tag(&names)
    }
}

/// The tags a conversation's name carries where it is not drawn beneath
/// its manager.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub manager: bool,
    pub member: Option<String>,
}

impl Roster {
    pub fn tags(&self, key: &str) -> Tags {
        Tags {
            manager: self.is_manager(key),
            member: self.member_tag(key),
        }
    }

    /// The tags of `key` drawn beneath `manager`: its member tag names only
    /// its other managers.
    pub fn tags_beneath(&self, key: &str, manager: &str) -> Tags {
        let others: Vec<String> = self
            .managers_of(key)
            .iter()
            .filter(|other| *other != manager)
            .filter_map(|other| self.names.get(other).cloned())
            .collect();
        Tags {
            manager: self.is_manager(key),
            member: others_tag(&others),
        }
    }
}

/// A name and its tags fitted to a row's width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fitted {
    /// `[Manager] `, or the manager glyph and a space when the row is too
    /// narrow for the word; empty for an agent that manages nothing.
    pub manager: String,
    pub name: String,
    /// ` ↳ <manager>`, or empty.
    pub member: String,
}

impl Fitted {
    pub fn width(&self) -> usize {
        width(&self.manager) + width(&self.name) + width(&self.member)
    }
}

/// `name` and its tags in `cells`: the tags stay whole while the name gives
/// way, down to a few cells; only then does `[Manager]` become `glyph`, and
/// the member tag shorten.
pub fn fit(name: &str, manager: bool, glyph: &str, member: Option<&str>, cells: usize) -> Fitted {
    let keeps = width(name).min(NAME_KEEPS);
    let tag = format!("{MANAGER_TAG} ");
    let manager = if !manager {
        String::new()
    } else if cells >= width(&tag) + keeps {
        tag
    } else if !glyph.is_empty() && cells >= width(glyph) + 1 + keeps.min(1) {
        format!("{glyph} ")
    } else {
        String::new()
    };
    let room = cells.saturating_sub(width(&manager));
    let Some(member) = member.map(|tag| format!(" {tag}")) else {
        return Fitted {
            manager,
            name: head(name, room),
            member: String::new(),
        };
    };
    let name_room = room.saturating_sub(width(&member)).max(keeps).min(room);
    let name = head(name, name_room);
    let member = head(&member, room.saturating_sub(width(&name)));
    // A tag cut to its arrow alone says nothing.
    let member = if width(&member) < 4 {
        String::new()
    } else {
        member
    };
    Fitted {
        manager,
        name,
        member,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_tag_names_each_listed_manager() {
        let mut roster = Roster::default();
        roster.add("a", true, &[], "✳ Lead");
        roster.add("b", true, &[], "QA");
        roster.add(
            "m",
            false,
            &["a".into(), "gone".into(), "b".into()],
            "Member",
        );
        assert_eq!(roster.member_tag("m").as_deref(), Some("↳ Lead, QA"));
        assert_eq!(roster.managers_of("m"), ["a", "gone", "b"]);
        assert_eq!(roster.member_tag("a"), None);
        assert_eq!(others_tag(&["QA".into()]).as_deref(), Some("↳ also QA"));
        assert_eq!(others_tag(&[]), None);
    }

    #[test]
    fn a_manager_name_drops_status_glyphs_and_shortens() {
        assert_eq!(
            manager_name("✳ Fix the login").as_deref(),
            Some("Fix the login")
        );
        assert_eq!(manager_name("  ").as_deref(), None);
        let long = manager_name("Review team agents and await requests").unwrap();
        assert!(long.chars().count() <= NAME_LIMIT);
        assert_eq!(long, "Review team agents and…");
    }

    #[test]
    fn the_tags_stay_while_the_name_gives_way() {
        let fitted = fit("Write the parser tests", true, "⚑", None, 20);
        assert_eq!(fitted.manager, "[Manager] ");
        assert_eq!(fitted.name, "Write the…");
        assert_eq!(fitted.width(), 20);
        let fitted = fit("Write the parser tests", false, "⚑", Some("↳ Lead"), 16);
        assert_eq!(fitted.name, "Write th…");
        assert_eq!(fitted.member, " ↳ Lead");
        // Wide enough, nothing is cut.
        let fitted = fit("Tests", false, "⚑", Some("↳ Lead"), 40);
        assert_eq!(
            (fitted.name.as_str(), fitted.member.as_str()),
            ("Tests", " ↳ Lead")
        );
    }

    #[test]
    fn a_narrow_row_keeps_some_name_with_the_glyph() {
        let fitted = fit("Write the parser tests", true, "⚑", None, 12);
        assert_eq!(fitted.manager, "⚑ ");
        assert_eq!(fitted.name, "Write the…");
        // A short name needs little room.
        assert_eq!(fit("Ok", true, "⚑", None, 12).manager, "[Manager] ");
        // The member tag shortens only once the name is down to a few cells.
        let fitted = fit(
            "Write the parser tests",
            false,
            "",
            Some("↳ Review team agents"),
            14,
        );
        assert_eq!(fitted.name, "Write…");
        assert_eq!(fitted.member, " ↳ Revi…");
    }

    #[test]
    fn an_unknown_manager_gives_no_member_tag() {
        let mut roster = Roster::default();
        roster.add("lead", true, &[], "Lead");
        roster.add("member", false, &["lead".into()], "Member");
        roster.add("stray", false, &["gone".into()], "Stray");
        assert!(roster.is_manager("lead"));
        assert_eq!(roster.member_tag("member").as_deref(), Some("↳ Lead"));
        assert_eq!(roster.member_tag("stray"), None);
        assert_eq!(roster.member_tag("lead"), None);
    }

    #[test]
    fn beneath_its_manager_a_member_names_only_its_others() {
        let mut roster = Roster::default();
        roster.add("lead", true, &[], "Lead");
        roster.add("qa", true, &[], "QA");
        roster.add("one", false, &["lead".into()], "One");
        roster.add("both", false, &["lead".into(), "qa".into()], "Both");
        assert_eq!(roster.tags_beneath("one", "lead"), Tags::default());
        let both = roster.tags_beneath("both", "lead");
        assert_eq!(both.member, others_tag(&["QA".into()]));
        assert!(!both.manager);
    }
}
