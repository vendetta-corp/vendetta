//! Names in a group: each once, and whom an `@` in a reply names.

use crate::model::{Group, No, OWNER};
use pulldown_cmark::{Event, Parser, Tag};
use std::ops::Range;
use vendetta_protocol::group_prompt::{MAX_NAME, plain_name};

/// The word for the owner, as a prompt says it, and who else no agent may be
/// called as.
const RESERVED: [&str; 3] = ["owner", "the owner", "Vendetta"];

/// Whether two names read the same.
pub(crate) fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// `name` as the group shows it, with a number when one of `taken` or a
/// reserved word reads the same.
pub(crate) fn unique(name: &str, taken: &[&str]) -> String {
    let plain = plain_name(name);
    let plain = if plain.is_empty() { "Agent" } else { &plain };
    let free = |name: &str| !RESERVED.iter().chain(taken).any(|taken| same(taken, name));
    if free(plain) {
        return plain.to_owned();
    }
    (2..)
        .map(|number| {
            let number = format!(" {number}");
            let kept: String = plain.chars().take(MAX_NAME - number.len()).collect();
            format!("{}{number}", kept.trim_end())
        })
        .find(|name| free(name))
        .unwrap_or_default()
}

/// Whether `text` goes on with `name`, whole and in any case. A mark a prompt
/// puts in a name, before an `@` or in some words, is no part of it.
fn goes_on(text: &str, name: &str) -> bool {
    let mut text = text.chars().peekable();
    for wanted in name.chars() {
        if wanted != '\\' {
            text.next_if_eq(&'\\');
        }
        let fits = text.next().is_some_and(|got| {
            got == wanted
                || (got.is_whitespace() && wanted.is_whitespace())
                || got.to_lowercase().eq(wanted.to_lowercase())
        });
        if !fits {
            return false;
        }
    }
    !(name.ends_with(char::is_alphanumeric) && text.next().is_some_and(char::is_alphanumeric))
}

/// Where `text` is code, in order.
fn code(text: &str) -> Vec<Range<usize>> {
    Parser::new(text)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))))
        .map(|(_, range)| range)
        .collect()
}

/// Whom `text` names: `@` and a name, in quotes or not, in any case, the
/// longest that fits, outside code. Of two that read the same the first in
/// `names` counts. One inside a word names nobody, nor one behind a backslash,
/// as a prompt quotes what others wrote.
fn find(text: &str, names: &[(&str, No)]) -> Vec<No> {
    let mut names = names.to_vec();
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.chars().count()));
    let code = code(text);
    let mut found = Vec::new();
    for (at, _) in text.match_indices('@') {
        let inside = code[..code.partition_point(|range| range.start <= at)]
            .last()
            .is_some_and(|range| range.end > at);
        let before = text[..at].chars().next_back();
        if inside || before.is_some_and(|before| before == '\\' || before.is_alphanumeric()) {
            continue;
        }
        let rest = &text[at + 1..];
        let rest = rest.strip_prefix(['"', '“']).unwrap_or(rest);
        if let Some((_, no)) = names
            .iter()
            .find(|(name, _)| !name.is_empty() && goes_on(rest, name))
            && !found.contains(no)
        {
            found.push(*no);
        }
    }
    found
}

impl Group {
    /// The names nobody else may take, but `no`'s own.
    pub(crate) fn taken(&self, no: No) -> Vec<&str> {
        self.agents()
            .map(|member| (member.no, member.name.as_str()))
            .chain(
                self.readers()
                    .map(|person| (person.no, person.name.as_str())),
            )
            .chain([(OWNER, self.owner.as_str())])
            .filter(|(other, _)| *other != no)
            .map(|(_, name)| name)
            .collect()
    }

    /// Whom a reply of member `no` in `turn` names: agents, people and the
    /// owner, never the writer. A name counts as it was when the turn began,
    /// then as it is now.
    pub fn named(&self, no: No, turn: Option<&str>, text: &str) -> Vec<No> {
        let began = turn
            .and_then(|turn| self.turn(turn))
            .map(|turn| turn.at_ms)
            .unwrap_or(i64::MAX);
        let then = self.members.iter().filter_map(|member| {
            let was = member.was.iter().find(|was| was.until_ms > began)?;
            Some((was.name.as_str(), member.no))
        });
        let names: Vec<(&str, No)> = then
            .chain(
                self.agents()
                    .map(|member| (member.name.as_str(), member.no)),
            )
            .chain(
                self.readers()
                    .map(|person| (person.name.as_str(), person.no)),
            )
            .chain([
                (self.owner.as_str(), OWNER),
                (RESERVED[0], OWNER),
                (RESERVED[1], OWNER),
            ])
            .collect();
        let mut found = find(text, &names);
        found.retain(|named| *named != no && (self.is_agent(*named) || self.is_reader(*named)));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [(&str, No); 7] = [
        ("Backend", 1),
        ("Backend API", 2),
        ("iOS app", 3),
        ("Fix @mentions", 4),
        ("Ana (agent)", 5),
        ("Ana", 6),
        ("Orchestrate", 7),
    ];

    #[test]
    fn an_at_and_a_name_names_the_longest_that_fits() {
        for (text, named) in [
            ("@Backend API, look", vec![2]),
            ("@backend api look", vec![2]),
            ("@Backend, look", vec![1]),
            ("@Backend APIs are slow", vec![1]),
            ("@Backends", vec![]),
            ("**@iOS app** and @Backend's", vec![3, 1]),
            ("@\"iOS app\": done?", vec![3]),
            ("@iOS\napp", vec![3]),
            ("@iOS app, again @iOS app", vec![3]),
            ("@Fix @mentions and @Fix \\@mentions", vec![4]),
            ("@O\\rchestrate and @orchestrate", vec![7]),
            ("@Ana (agent), not @Ana", vec![5, 6]),
            ("mail me@Backend", vec![]),
            ("> \\@iOS app said so", vec![]),
            ("iOS app is done", vec![]),
            ("@", vec![]),
        ] {
            assert_eq!(find(text, &NAMES), named, "{text}");
        }
    }

    #[test]
    fn a_name_in_code_names_nobody() {
        for (text, named) in [
            ("`@iOS app` then @Backend", vec![1]),
            ("```\n@iOS app\n```\n@Backend", vec![1]),
            ("```sh\n@iOS app\n@Backend", vec![]),
            ("text\n\n    @iOS app\n\n@Backend", vec![1]),
            ("a ` alone @iOS app", vec![3]),
        ] {
            assert_eq!(find(text, &NAMES), named, "{text}");
        }
        // As long as a reply may be, in one pass.
        let long = "`@iOS app` @x ".repeat(80_000);
        assert_eq!(find(&long, &NAMES), Vec::<No>::new());
    }

    #[test]
    fn equal_names_take_a_number() {
        assert_eq!(unique(" iOS\napp ", &[]), "iOS app");
        assert_eq!(unique("ios App", &["iOS app"]), "ios App 2");
        assert_eq!(unique("iOS app", &["iOS app", "IOS APP 2"]), "iOS app 3");
        assert_eq!(unique("vendetta", &[]), "vendetta 2");
        assert_eq!(unique("The owner", &[]), "The owner 2");
        assert_eq!(unique("\"\u{200b}\"", &[]), "Agent");
        let long = "x".repeat(200);
        let first = unique(&long, &[]);
        let second = unique(&long, &[&first]);
        assert_eq!(second.chars().count(), MAX_NAME);
        assert!(second.ends_with(" 2") && !same(&first, &second));
        // What a prompt shows is the name itself.
        for name in [&first, &second] {
            assert_eq!(&plain_name(name), name);
        }
    }
}
