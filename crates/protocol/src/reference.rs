//! References to an agent's chat and to one final reply in it:
//! `muxscope://conversation/HASH` and `muxscope://conversation/HASH/reply/ANCHOR`.
//!
//! `HASH` names a conversation by its key alone, and `ANCHOR` a final reply by
//! its text, so every client and transport can find both without asking.

use sha2::{Digest, Sha256};

/// What every reference link starts with.
pub const PREFIX: &str = "muxscope://conversation/";

/// Hex digits in a conversation hash.
pub const HASH_LEN: usize = 32;
/// Hex digits in a reply anchor.
pub const ANCHOR_LEN: usize = 16;

/// A parsed reference: a conversation, and maybe one final reply in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reference {
    pub hash: String,
    pub anchor: Option<String>,
}

/// The first 32 lowercase hex digits of SHA-256 over a conversation key.
pub fn conversation_hash(key: &str) -> String {
    hex(&Sha256::digest(key.as_bytes()), HASH_LEN)
}

/// The first 16 lowercase hex digits of SHA-256 over `"agent\n"` and the
/// final reply's trimmed text: the text `muxscope agent messages` returns,
/// before any transport renders it.
pub fn reply_anchor(text: &str) -> String {
    hex(
        &Sha256::digest(format!("agent\n{}", text.trim())),
        ANCHOR_LEN,
    )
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
        let key = "muxscope:conversation:v1/5:codex/12:019a-session";
        assert_eq!(conversation_hash(key), "73d64dfaf18351a9d8f0051426613ff8");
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

    #[test]
    fn an_anchor_hashes_the_trimmed_reply_as_the_agents() {
        // SHA-256("agent\nhi") begins with these 16 digits.
        let expected = "971c04ef6119d2da";
        assert_eq!(reply_anchor("hi"), expected);
        assert_eq!(reply_anchor("\n  hi \n"), expected);
        assert_ne!(reply_anchor("hi there"), expected);
        assert_ne!(reply_anchor("Hi"), expected);
    }

    #[test]
    fn links_round_trip() {
        let hash = conversation_hash("conversation-a");
        let anchor = reply_anchor("The login fix is done.");
        let chat = link(&hash, None);
        assert_eq!(chat, format!("muxscope://conversation/{hash}"));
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
            format!("muxscope://conversation/{hash}/reply/{anchor}")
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
                " MUXSCOPE://Conversation/{}/reply/{anchor} ",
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
            format!("muxscope://conversation/{}", &hash[1..]),
            format!("muxscope://conversation/{hash}0"),
            format!("muxscope://conversation/{}g", &hash[1..]),
            format!("muxscope://conversation/{hash}/"),
            format!("muxscope://conversation/{hash}/reply/"),
            format!("muxscope://conversation/{hash}/reply/{}", &anchor[1..]),
            format!("muxscope://conversation/{hash}/reply/{anchor}/"),
            format!("muxscope://conversation/{hash}/reply/{anchor}?x=1"),
            format!("muxscope://conversation/{hash}?reply={anchor}"),
            format!("muxscope://conversation/{hash}#x"),
            format!("muxscope://topic/{hash}"),
            format!("https://conversation/{hash}"),
            "muxscope://pair?url=wss%3A%2F%2Fhost&code=X".into(),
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
