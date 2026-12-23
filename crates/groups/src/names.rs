//! Names in a group: each once, and whom an `@` in a reply names.

use crate::model::{Group, Kind, No, OWNER};
use pulldown_cmark::{Event, Parser, Tag};
use std::cmp::Reverse;
use vendetta_protocol::group_prompt::{MAX_NAME, plain_name, unmarked};

/// The word for the owner, as a prompt says it, and who else nobody may be
/// called as.
const RESERVED: [&str; 3] = ["owner", "the owner", "Vendetta"];

/// How a name or a text reads: two that read the same are the same to
/// everyone, whatever their case and spaces.
fn reads(text: &str) -> String {
    let mut read = String::with_capacity(text.len());
    for character in text.chars() {
        if !character.is_whitespace() {
            read.extend(character.to_lowercase());
        } else if !read.ends_with(' ') {
            read.push(' ');
        }
    }
    read
}

/// `name` as the group shows it, with a number when one of `taken` or a
/// reserved word reads the same.
fn unique(name: &str, taken: &[&str]) -> String {
    let plain = plain_name(name);
    let plain = if plain.is_empty() { "Agent" } else { &plain };
    let taken: Vec<String> = RESERVED.iter().chain(taken).map(|one| reads(one)).collect();
    let free = |name: &str| !taken.contains(&reads(name));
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

/// `text` with each piece of code in it as one character that is in no name.
fn without_code(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut from = 0;
    for (event, range) in Parser::new(text).into_offset_iter() {
        if matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))) && range.start >= from
        {
            plain.push_str(&text[from..range.start]);
            plain.push('\0');
            from = range.end;
        }
    }
    plain + &text[from..]
}

/// What comes behind `name` where `text` goes on with it whole, in quotes or
/// not.
fn behind<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let quoted = text.strip_prefix(['"', '“', '„']);
    let rest = [Some(text), quoted].into_iter().flatten();
    rest.filter_map(|text| text.strip_prefix(name))
        .find(|rest| {
            !(name.ends_with(char::is_alphanumeric) && rest.starts_with(char::is_alphanumeric))
        })
}

/// Whom `text` names: `@` and a name, in quotes or not, the longest that
/// fits, outside code. Of two that read the same the first in `names` counts.
/// One inside a word, a web address or another name names nobody.
fn find(text: &str, names: &[(&str, No)]) -> Vec<No> {
    let text = reads(&without_code(text));
    let mut names: Vec<(String, No)> = names.iter().map(|(name, no)| (reads(name), *no)).collect();
    names.retain(|(name, _)| !name.is_empty());
    names.sort_by_key(|(name, _)| Reverse(name.chars().count()));
    let mut found = Vec::new();
    let (mut from, mut address) = (0, false);
    while let Some(at) = text[from..].find('@').map(|at| from + at) {
        let since = &text[from..at];
        let word = since.rsplit(' ').next().unwrap_or_default();
        address = word.contains("://") || (address && word.len() == since.len());
        from = at + 1;
        if address || text[..at].ends_with(char::is_alphanumeric) {
            continue;
        }
        let named = names
            .iter()
            .find_map(|(name, no)| Some((behind(&text[from..], name)?, *no)));
        if let Some((rest, no)) = named {
            from = text.len() - rest.len();
            if !found.contains(&no) {
                found.push(no);
            }
        }
    }
    found
}

impl Group {
    /// Everyone here by name: the owner, the people, the agents.
    fn names(&self) -> impl Iterator<Item = (No, &str)> {
        let people = self.readers().map(|one| (one.no, one.name.as_str()));
        let agents = self.agents().map(|one| (one.no, one.name.as_str()));
        [(OWNER, self.owner.as_str())]
            .into_iter()
            .chain(people)
            .chain(agents)
    }

    /// Calls `no` so, with a number if one it gives way to is: an agent gives
    /// way to everyone, a person to the owner and people. What was, if that is
    /// another name.
    pub(crate) fn call(&mut self, no: No, name: &str) -> Option<Kind> {
        let agent = self.is_agent(no);
        let taken = self
            .names()
            .filter(|(other, _)| *other != no && (agent || !self.is_agent(*other)))
            .map(|(_, name)| name)
            .collect::<Vec<_>>();
        let name = match no {
            OWNER => plain_name(name),
            _ => unique(name, &taken),
        };
        let is = if no == OWNER {
            &mut self.owner
        } else if agent {
            &mut self.member_mut(no)?.name
        } else {
            &mut self.person_mut(no)?.name
        };
        (*is != name).then(|| Kind::Renamed {
            was: std::mem::replace(is, name.clone()),
            name,
        })
    }

    /// The others who are called as `no` is.
    pub(crate) fn namesakes(&self, no: No) -> Vec<(No, String)> {
        let name = self.names().find(|(other, _)| *other == no);
        let Some(name) = name.map(|(_, name)| reads(name)) else {
            return Vec::new();
        };
        self.names()
            .filter(|(other, is)| *other != no && reads(is) == name)
            .map(|(other, is)| (other, is.to_owned()))
            .collect()
    }

    /// Whom a reply of member `no` in `turn` names: agents, people and the
    /// owner, never the writer. A name counts as it was when the turn began,
    /// then as it is now. The marks it repeats from its prompts are no part of
    /// what it says.
    pub fn named(&self, no: No, turn: Option<&str>, text: &str) -> Vec<No> {
        let harness = self.member(no).map_or("", |member| &member.harness);
        let text = &unmarked(harness, text);
        let began = turn
            .and_then(|turn| self.turn(turn))
            .map_or(i64::MAX, |turn| turn.at_ms);
        let since = self.entries.iter().filter(|entry| entry.at_ms > began);
        let then = since.filter_map(|entry| match &entry.kind {
            Kind::Renamed { was, .. } => Some((was.as_str(), *entry.to.first()?)),
            _ => None,
        });
        let now = self.names().map(|(no, name)| (name, no));
        let names: Vec<(&str, No)> = then
            .chain(now)
            .chain([(RESERVED[0], OWNER), (RESERVED[1], OWNER)])
            .collect();
        let mut found = find(text, &names);
        found.retain(|named| *named != no && (self.is_agent(*named) || self.is_reader(*named)));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [(&str, No); 9] = [
        ("Backend", 1),
        ("Backend API", 2),
        ("iOS app", 3),
        ("Fix @mentions", 4),
        ("Ana (agent)", 5),
        ("Ana", 6),
        ("Orchestrate", 7),
        ("“Best” app", 8),
        ("Fix @Backend", 9),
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
            ("@Fix @mentions and @orchestrate", vec![4, 7]),
            ("@Ana (agent), not @Ana", vec![5, 6]),
            ("mail me@Backend", vec![]),
            ("@Ana@Backend", vec![6]),
            ("@“Best” app, @\"“Best” app\"", vec![8]),
            ("@„Ana“", vec![6]),
            ("@ios\u{a0}\u{a0}app", vec![3]),
            // A name inside a name, and in a web address.
            ("@Fix @Backend first", vec![9]),
            ("see https://x.example/@Ana, @Backend", vec![1]),
            ("https://x.example/a@@Ana/@Ana", vec![]),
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
        assert_eq!(unique("The\u{a0}owner", &[]), "The\u{a0}owner 2");
        assert_eq!(unique("iOS\u{a0}app", &["ios  app"]), "iOS\u{a0}app 2");
        let long = "x".repeat(200);
        let first = unique(&long, &[]);
        let second = unique(&long, &[&first]);
        assert_eq!(second.chars().count(), MAX_NAME);
        assert!(second.ends_with(" 2") && reads(&first) != reads(&second));
        // What a prompt shows is the name itself.
        for name in [&first, &second] {
            assert_eq!(&plain_name(name), name);
        }
    }
}
