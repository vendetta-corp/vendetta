//! Names in a group: each once.

use vendetta_group_names::reads;
use vendetta_protocol::group_prompt::{MAX_NAME, plain_name};

/// The word for the owner, as a prompt says it, and who else nobody may be
/// called as.
pub const RESERVED: [&str; 3] = ["owner", "the owner", "Vendetta"];

/// `name` as the group shows it, with a number when one of `taken` or a
/// reserved word reads the same.
pub(crate) fn unique(name: &str, taken: &[&str]) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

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
