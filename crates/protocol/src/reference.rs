//! References to an agent's chat and to one final reply in it:
//! `vendetta://conversation/HASH` and `vendetta://conversation/HASH/reply/ANCHOR`.
//!
//! `HASH` names a conversation by its key inside every wrapper
//! (`vendetta_app_wire::conversation`), and `ANCHOR` a final reply by its
//! text, so every client and transport can find both without asking.

use sha2::{Digest, Sha256};

/// What every reference link starts with.
pub const PREFIX: &str = "vendetta://conversation/";

pub use vendetta_app_wire::conversation::{
    ANCHOR_LEN, HASH_LEN, conversation_hash, key_hash, link_hashes, link_keys, names, opened,
    place_hash, reply_anchor,
};

/// Each hash a link may name `key`'s conversation by on worker `own`: every
/// [`link_hashes`], and its [`place_hash`], also the one from before the worker
/// joined, as an alert still on a phone has it.
pub fn hashes_here(key: &str, own: Option<&str>) -> impl Iterator<Item = String> {
    link_hashes(key).chain([place_hash(key, own), place_hash(key, None)])
}

/// Whether a link's `hash` names the conversation `key` of worker `own`.
pub fn names_here(key: &str, own: Option<&str>, hash: &str) -> bool {
    !key.is_empty() && hashes_here(key, own).any(|name| name.eq_ignore_ascii_case(hash))
}

/// Whether a link's `hash` names the conversation of `entry`, one of
/// `list_agents` or `list_history` as worker `own` has it: by its
/// `conversation_key`, or one of its `early_keys` ([`link_keys`]).
pub fn names_entry(entry: &serde_json::Value, own: Option<&str>, hash: &str) -> bool {
    let early = entry["early_keys"].as_array().into_iter().flatten();
    link_keys(
        entry["conversation_key"].as_str().unwrap_or_default(),
        early.filter_map(serde_json::Value::as_str),
        entry["process_key_spent"] == true,
    )
    .any(|key| names_here(key, own, hash))
}

/// A parsed reference: a conversation, and maybe one final reply in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reference {
    pub hash: String,
    pub anchor: Option<String>,
}

/// Lowercase hex SHA-256 over a prompt's trimmed text: how the worker's
/// `prompts` listing names a prompt's text, so a router can tell which
/// prompt a transcript shows without the text being kept.
pub fn prompt_hash(text: &str) -> String {
    hex(&Sha256::digest(text.trim().as_bytes()), 64)
}

/// The link to a conversation's chat, or to one final reply in it.
pub fn link(hash: &str, anchor: Option<&str>) -> String {
    match anchor {
        Some(anchor) => format!("{PREFIX}{hash}/reply/{anchor}"),
        None => format!("{PREFIX}{hash}"),
    }
}

/// The reference a link names, when it is exactly one of the two forms. The
/// scheme and hex digits may be in either case; the result is lowercase.
pub fn parse(url: &str) -> Option<Reference> {
    let url = url.trim();
    let rest = url
        .get(..PREFIX.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
        .map(|_| &url[PREFIX.len()..])?;
    let (hash, anchor) = match rest.split_once('/') {
        None => (rest, None),
        Some((hash, tail)) => (hash, Some(tail.strip_prefix("reply/")?)),
    };
    let hex_of = |text: &str, len: usize| {
        (text.len() == len && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| text.to_ascii_lowercase())
    };
    Some(Reference {
        hash: hex_of(hash, HASH_LEN)?,
        anchor: match anchor {
            Some(anchor) => Some(hex_of(anchor, ANCHOR_LEN)?),
            None => None,
        },
    })
}

/// The web client's deep link for a reference: `<web base>/?conversation=HASH`
/// with `&reply=ANCHOR` for a reply, `<web base>` from the app's `public_url`
/// as for pages.
pub fn web_link(public_url: &str, reference: &Reference) -> Option<String> {
    let base = crate::web_base(public_url)?;
    Some(match &reference.anchor {
        Some(anchor) => format!("{base}?conversation={}&reply={anchor}", reference.hash),
        None => format!("{base}?conversation={}", reference.hash),
    })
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

    #[test]
    fn hashes_and_anchors_are_fixed_length_lowercase_hex() {
        // SHA-256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        assert_eq!(conversation_hash("abc"), "ba7816bf8f01cfea414140de5dae2223");
        let key = "vendetta:conversation:v1/5:codex/12:019a-session";
        assert_eq!(conversation_hash(key), "69c1a6c47d33a90d320fe46e4b2c9105");
        assert_ne!(conversation_hash(key), conversation_hash("other"));
        for value in [conversation_hash(key), reply_anchor("Done.")] {
            assert!(
                value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
        }
        assert_eq!(conversation_hash(key).len(), HASH_LEN);
        assert_eq!(reply_anchor("Done.").len(), ANCHOR_LEN);
    }

    /// The host's own agent, its session's copies in a sandbox and on another
    /// worker, and one a person shares: no two places share a name, joined or
    /// not, and none is the one links use.
    #[test]
    fn a_place_names_its_conversation_alone_joined_or_not() {
        let own = crate::serialized_key("conversation", &["claude", "s"]);
        let boxed = crate::sandbox_key("shop", &own).unwrap();
        let shared = crate::peer_key("ana", &boxed).unwrap();
        let (a, b) = ("90f3161ee73892d5", "55e5406ca6170074");
        let theirs = crate::worker_key(b, &own).unwrap();
        let mut all = Vec::new();
        for joined in [None, Some(a)] {
            let names = [&own, &boxed, &shared, &theirs].map(|key| place_hash(key, joined));
            for (at, name) in names.iter().enumerate() {
                assert!(!names[..at].contains(name), "{joined:?} {at}");
                assert_ne!(*name, conversation_hash(&own), "{joined:?} {at}");
            }
            all.push(names);
        }
        // Another worker's agent is named here as it names itself; the worker's
        // own change with its id.
        assert_eq!(all[1][3], place_hash(&own, Some(b)));
        assert_eq!(all[0][2..], all[1][2..]);
        assert_ne!(all[0][0], all[1][0]);

        // An alert opens its agent's chat, one from before joining too, and no copy's.
        for alert in [&all[0][0], &all[1][0]] {
            assert!(names_here(&own, Some(a), alert));
            assert!(!names_here(&boxed, Some(a), alert));
            assert!(!names_here(&theirs, Some(a), alert));
        }
        for key in [&own, &boxed, &theirs] {
            assert!(names_here(key, Some(a), &conversation_hash(&own)));
        }
    }

    /// A link made before the session, in a sandbox or by its host, names the
    /// entry that lists that key, in either place, and no other's.
    #[test]
    fn an_entry_is_named_by_its_early_keys() {
        let process = crate::process_key("boot", "claude", 7, "11");
        let own = crate::serialized_key("conversation", &["claude", "s"]);
        let wrap = |key: &str| crate::sandbox_key("shop", key).unwrap();
        let hash = conversation_hash(&process);
        for (key, early) in [(own.clone(), process.clone()), (wrap(&own), wrap(&process))] {
            let entry = serde_json::json!({"conversation_key": key, "early_keys": [early]});
            assert!(names_entry(&entry, None, &hash));
            assert!(names_entry(&entry, None, &conversation_hash(&own)));
            assert!(!names_entry(&entry, None, &conversation_hash("other")));
            let after = serde_json::json!({"conversation_key": key, "process_key": early});
            assert!(!names_entry(&after, None, &hash));
            let spent = serde_json::json!({"conversation_key": early, "process_key_spent": true});
            assert!(!names_entry(&spent, None, &hash));
        }
    }

    #[test]
    fn links_round_trip() {
        let hash = conversation_hash("conversation-a");
        let anchor = reply_anchor("The login fix is done.");
        let chat = link(&hash, None);
        assert_eq!(chat, format!("vendetta://conversation/{hash}"));
        assert_eq!(
            parse(&chat),
            Some(Reference {
                hash: hash.clone(),
                anchor: None
            })
        );
        let reply = link(&hash, Some(&anchor));
        assert_eq!(
            reply,
            format!("vendetta://conversation/{hash}/reply/{anchor}")
        );
        assert_eq!(
            parse(&reply),
            Some(Reference {
                hash: hash.clone(),
                anchor: Some(anchor.clone())
            })
        );
        assert_eq!(
            parse(&format!(
                " VENDETTA://Conversation/{}/reply/{anchor} ",
                hash.to_uppercase()
            )),
            Some(Reference {
                hash,
                anchor: Some(anchor)
            })
        );
    }

    #[test]
    fn anything_else_is_not_a_reference() {
        let hash = "0123456789abcdef0123456789abcdef";
        let anchor = "0123456789abcdef";
        for bad in [
            String::new(),
            format!("vendetta://conversation/{}", &hash[1..]),
            format!("vendetta://conversation/{hash}0"),
            format!("vendetta://conversation/{}g", &hash[1..]),
            format!("vendetta://conversation/{hash}/"),
            format!("vendetta://conversation/{hash}/reply/"),
            format!("vendetta://conversation/{hash}/reply/{}", &anchor[1..]),
            format!("vendetta://conversation/{hash}/reply/{anchor}/"),
            format!("vendetta://conversation/{hash}/reply/{anchor}?x=1"),
            format!("vendetta://conversation/{hash}?reply={anchor}"),
            format!("vendetta://conversation/{hash}#x"),
            format!("vendetta://topic/{hash}"),
            format!("https://conversation/{hash}"),
            "vendetta://pair?url=wss%3A%2F%2Fhost&code=X".into(),
        ] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn web_links_use_the_pages_base() {
        let url = "wss://host.ts.net:8743/v1";
        let chat = parse(&link("0123456789abcdef0123456789abcdef", None)).unwrap();
        assert_eq!(
            web_link(url, &chat).as_deref(),
            Some("https://host.ts.net:8743/?conversation=0123456789abcdef0123456789abcdef")
        );
        let reply = Reference {
            anchor: Some("fedcba9876543210".into()),
            ..chat
        };
        assert_eq!(
            web_link(url, &reply).as_deref(),
            Some(
                "https://host.ts.net:8743/?conversation=0123456789abcdef0123456789abcdef\
                 &reply=fedcba9876543210"
            )
        );
        assert_eq!(web_link("not a url", &reply), None);
    }
}
