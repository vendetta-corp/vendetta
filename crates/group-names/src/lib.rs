//! Whom an `@` in a group chat's message names: what its keeper asks by, and an app says before the
//! message is sent.

use pulldown_cmark::{Event, Parser, Tag};
use std::cmp::Reverse;

/// How a name or a text reads: two that read the same are the same to
/// everyone, whatever their case and spaces.
pub fn reads(text: &str) -> String {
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
pub fn find(text: &str, names: &[(&str, u32)]) -> Vec<u32> {
    let text = reads(&without_code(text));
    let mut names: Vec<(String, u32)> = names.iter().map(|(name, no)| (reads(name), *no)).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [(&str, u32); 9] = [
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
        assert_eq!(find(&long, &NAMES), Vec::<u32>::new());
    }
}
