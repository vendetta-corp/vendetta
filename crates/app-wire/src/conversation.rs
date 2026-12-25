//! What a reference link names a conversation by, for the worker, messaging,
//! and the apps (through `vendetta_kit::references`) alike.
//!
//! Every place that lists a conversation wraps its key as its own: a host
//! around its sandboxes' keys, a coordinator around its workers', a person
//! around those shared with them. A link hashes the key inside every wrapper,
//! so it reads the same wherever it is written and wherever it is opened.
//! Nothing else hashes or compares a `conversation_key` for a link.

use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// Hex digits in a conversation hash.
pub const HASH_LEN: usize = 32;
/// Hex digits in a reply anchor.
pub const ANCHOR_LEN: usize = 16;

/// The kinds of key that wrap another key, `NAME` and the inner key.
const WRAPPERS: [&str; 3] = ["worker", "peer", "machine"];

/// Length-prefixed, self-describing identity keys shared by the core and plugins.
pub fn serialized_key(kind: &str, values: &[&str]) -> String {
    let extra: usize = values.iter().map(|v| 5 + v.len()).sum();
    let mut key = String::with_capacity(12 + kind.len() + extra);
    let _ = write!(&mut key, "vendetta:{kind}:v1");
    for value in values {
        let _ = write!(&mut key, "/{}:{}", value.len(), value);
    }
    key
}

/// The values of a `vendetta:KIND:v1/<len>:<value>…` key with exactly `N` of them.
pub fn key_parts<'a, const N: usize>(key: &'a str, kind: &str) -> Option<[&'a str; N]> {
    let mut rest = key
        .strip_prefix("vendetta:")?
        .strip_prefix(kind)?
        .strip_prefix(":v1")?;
    let mut parts = [""; N];
    for part in &mut parts {
        let (length, value) = rest.strip_prefix('/')?.split_once(':')?;
        if length.is_empty() || (length.len() > 1 && length.starts_with('0')) {
            return None;
        }
        let (value, remaining) = value.split_at_checked(length.parse().ok()?)?;
        *part = value;
        rest = remaining;
    }
    rest.is_empty().then_some(parts)
}

/// Who wraps `key`, as `(kind, name)`, and the key inside.
fn unwrapped(key: &str) -> Option<((&'static str, &str), &str)> {
    WRAPPERS.into_iter().find_map(|kind| {
        let [name, inner] = key_parts::<2>(key, kind)?;
        Some(((kind, name), inner))
    })
}

/// `key`, then the key inside each wrapper, down to the conversation's own.
pub fn layers(key: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(key), |key| unwrapped(key).map(|(_, inner)| inner))
}

/// Who wraps `key`, outermost first: where it is seen from here.
fn place(key: &str) -> Vec<(&'static str, &str)> {
    layers(key)
        .filter_map(|key| unwrapped(key).map(|(wrapper, _)| wrapper))
        .collect()
}

/// The hash a link names a conversation by: the first 32 lowercase hex digits
/// of SHA-256 over its key inside every wrapper.
pub fn conversation_hash(key: &str) -> String {
    key_hash(layers(key).last().unwrap_or(key))
}

/// The hash of `key` itself, wrappers and all: one place's name for a
/// conversation, telling apart two places that hold the same session.
pub fn key_hash(key: &str) -> String {
    hex(&Sha256::digest(key.as_bytes()), HASH_LEN)
}

/// The name of this very conversation in this place, which its session's copies
/// elsewhere never share: a chat's `fleet_key`, and what an alert opens. `key`
/// is as this worker lists it, `own` this worker's id at its coordinator.
///
/// With an id, every endpoint of the fleet gives the same name. Without one the
/// name tells apart all this worker lists: its own agent, each sandbox's, and
/// each person's, and none of them is [`conversation_hash`], which links use
/// for them all. It cannot say which worker it is of, which only a fleet asks.
///
/// Joining, leaving, and joining again each change `own`, and the name with it:
/// whoever keeps one takes it again when the id read changes, and an id not
/// read yet is not `None`.
pub fn place_hash(key: &str, own: Option<&str>) -> String {
    let bare = |kind| key_parts::<2>(key, kind).is_some();
    if bare("conversation") || bare("machine") || key_parts::<4>(key, "process").is_some() {
        key_hash(&serialized_key("worker", &[own.unwrap_or_default(), key]))
    } else {
        // Another worker's or person's key names their place already.
        key_hash(key)
    }
}

/// Each hash a link may name `key`'s conversation by: [`conversation_hash`],
/// and for a link written before it was one, the hash of the key as its
/// writer's place saw it.
pub fn link_hashes(key: &str) -> impl Iterator<Item = String> {
    layers(key).map(key_hash)
}

/// Whether `key`, inside every wrapper, is a process's: a conversation's
/// before its harness names a session.
fn of_process(key: &str) -> bool {
    layers(key)
        .last()
        .is_some_and(|own| key_parts::<4>(own, "process").is_some())
}

/// The keys links name a conversation by: its own `key`, and the `early`
/// ones it was listed by before it had a session. Not its own while it is a
/// process key `spent` on another conversation.
pub fn link_keys<'k>(
    key: &'k str,
    early: impl IntoIterator<Item = &'k str>,
    spent: bool,
) -> impl Iterator<Item = &'k str> {
    let own = !key.is_empty() && !(spent && of_process(key));
    own.then_some(key).into_iter().chain(early)
}

/// Whether a link's `hash` names the conversation `key`.
pub fn names(key: &str, hash: &str) -> bool {
    !key.is_empty() && link_hashes(key).any(|own| own.eq_ignore_ascii_case(hash))
}

/// Which of the conversations a link names it opens, each given with its key
/// and whether it is live. Two places hold one session only once it moved or
/// was copied: the live one opens, then the one at the place of `from`, the
/// conversation the link is written in, then the nearest, then the first.
pub fn opened<'k, T>(
    named: impl IntoIterator<Item = (T, &'k str, bool)>,
    from: Option<&str>,
) -> Option<T> {
    let from = from.map(place);
    let mut best = None;
    for (item, key, live) in named {
        let at = place(key);
        let rank = (
            live,
            from.as_ref() == Some(&at),
            std::cmp::Reverse(at.len()),
        );
        if best.as_ref().is_none_or(|(_, held)| rank > *held) {
            best = Some((item, rank));
        }
    }
    best.map(|(item, _)| item)
}

/// The first 16 lowercase hex digits of SHA-256 over `"agent\n"` and the
/// final reply's trimmed text: the text `vendetta agent messages` returns,
/// before any transport renders it.
pub fn reply_anchor(text: &str) -> String {
    hex(
        &Sha256::digest(format!("agent\n{}", text.trim())),
        ANCHOR_LEN,
    )
}

fn hex(digest: &[u8], digits: usize) -> String {
    digest[..digits / 2]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../fixtures/kit/conversation_links.json"
        ))
        .unwrap()
    }

    #[test]
    fn a_conversation_has_one_hash_at_every_place() {
        let fixture = fixture();
        let hash = fixture["hash"].as_str().unwrap();
        for seen in fixture["seen"].as_array().unwrap() {
            let key = seen["key"].as_str().unwrap();
            assert_eq!(conversation_hash(key), hash, "{key}");
            assert_eq!(
                key_hash(key),
                seen["written_before"].as_str().unwrap(),
                "{key}"
            );
            assert!(names(key, hash) && names(key, &hash.to_uppercase()));
        }
        for key in fixture["others"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            assert_ne!(conversation_hash(key), hash, "{key}");
            assert!(!names(key, hash), "{key}");
        }
    }

    #[test]
    fn a_link_written_before_opens_wherever_its_key_is_inside() {
        let fixture = fixture();
        for case in fixture["before"].as_array().unwrap() {
            assert_eq!(
                names(
                    case["key"].as_str().unwrap(),
                    case["link"].as_str().unwrap()
                ),
                case["opens"].as_bool().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn of_two_places_holding_a_session_the_live_then_the_links_own_opens() {
        let own = "vendetta:conversation:v1/6:claude/1:s";
        let wrap = |kind: &str, name: &str, key: &str| {
            format!(
                "vendetta:{kind}:v1/{}:{name}/{}:{key}",
                name.len(),
                key.len()
            )
        };
        let boxed = wrap("machine", "shop", own);
        let other = wrap("machine", "shop", "vendetta:conversation:v1/6:claude/1:t");
        let both = |own_live, boxed_live| {
            [
                ("boxed", boxed.as_str(), boxed_live),
                ("own", own, own_live),
            ]
        };
        assert_eq!(opened(both(false, false), None), Some("own"));
        assert_eq!(opened(both(false, false), Some(&other)), Some("boxed"));
        assert_eq!(opened(both(true, false), Some(&other)), Some("own"));
        assert_eq!(opened(both(false, true), Some(own)), Some("boxed"));
        assert_eq!(opened(Vec::<((), &str, bool)>::new(), None), None);
    }

    #[test]
    fn a_spent_process_key_names_nothing_where_it_is_wrapped_too() {
        let process = "vendetta:process:v1/1:b/6:claude/1:7/1:1";
        let boxed = format!("vendetta:machine:v1/4:shop/{}:{process}", process.len());
        let session = "vendetta:conversation:v1/6:claude/1:s";
        let keys = |key, spent| link_keys(key, ["early"], spent).collect::<Vec<_>>();
        for key in [process, boxed.as_str(), session] {
            assert_eq!(keys(key, false), [key, "early"]);
        }
        assert_eq!(keys(process, true), ["early"]);
        assert_eq!(keys(&boxed, true), ["early"]);
        assert_eq!(keys(session, true), [session, "early"]);
        assert_eq!(keys("", false), ["early"]);
    }

    #[test]
    fn an_anchor_hashes_the_trimmed_reply_as_the_agents() {
        // SHA-256("agent\nhi") begins with these 16 digits.
        let expected = "971c04ef6119d2da";
        assert_eq!(reply_anchor("hi"), expected);
        assert_eq!(reply_anchor("\n  hi \n"), expected);
        assert_ne!(reply_anchor("hi there"), expected);
        assert_ne!(reply_anchor("Hi"), expected);
    }
}
