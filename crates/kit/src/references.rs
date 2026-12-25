//! Reference links, `vendetta://conversation/HASH` for an agent's chat and
//! `…/reply/ANCHOR` for one final reply in it (`docs/protocol.md`), and the
//! chat and message one names among those the apps hold.
use crate::chat::{State, key};
use crate::models::{AgentState, Topic};
use serde::Serialize;
use vendetta_app_wire as wire;
pub use vendetta_app_wire::conversation::{
    ANCHOR_LEN, HASH_LEN, conversation_hash, place_hash, reply_anchor,
};

const PREFIX: &str = "vendetta://conversation/";

/// A chat, by its conversation's hash, and one reply in it by its anchor; lowercase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Reference {
    pub hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

fn hex_of(text: &str, len: usize) -> Option<String> {
    (text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// The reference a link names when it is exactly one of the two forms, in
/// either case and with spaces around it.
pub fn parse(link: &str) -> Option<Reference> {
    let link = link.trim();
    let rest = link
        .get(..PREFIX.len())
        .filter(|p| p.eq_ignore_ascii_case(PREFIX))
        .map(|_| &link[PREFIX.len()..])?;
    // A query is ignored, and a trailing slash taken.
    let rest = rest.split_once('?').map_or(rest, |(path, _)| path);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (hash, anchor) = match rest.split_once('/') {
        None => (rest, None),
        Some((hash, tail)) => {
            let anchor = tail
                .get(..6)
                .filter(|r| r.eq_ignore_ascii_case("reply/"))
                .map(|_| &tail[6..])?;
            (hash, Some(anchor))
        }
    };
    Some(Reference {
        hash: hex_of(hash, HASH_LEN)?,
        anchor: match anchor {
            Some(anchor) => Some(hex_of(anchor, ANCHOR_LEN)?),
            None => None,
        },
    })
}

/// A reference from its parts, as a web address's `?conversation=&reply=`
/// gives them: none without a valid hash, and no anchor for an invalid one.
pub fn of_parts(hash: &str, anchor: Option<&str>) -> Option<Reference> {
    Some(Reference {
        hash: hex_of(hash.trim(), HASH_LEN)?,
        anchor: anchor.and_then(|a| hex_of(a.trim(), ANCHOR_LEN)),
    })
}

/// The link naming a reference.
pub fn link(reference: &Reference) -> String {
    match &reference.anchor {
        Some(anchor) => format!("{PREFIX}{}/reply/{anchor}", reference.hash),
        None => format!("{PREFIX}{}", reference.hash),
    }
}

/// A message's `refs` without entries that are not reference links, anchors
/// lowercase and invalid ones dropped; none when nothing is left.
pub fn clean(refs: Vec<wire::Ref>) -> Option<Vec<wire::Ref>> {
    let refs: Vec<wire::Ref> = refs
        .into_iter()
        .filter(|r| parse(&r.link).is_some())
        .map(|r| wire::Ref {
            topic: r.topic.filter(|t| !t.is_empty()),
            anchor: r.anchor.and_then(|a| hex_of(&a, ANCHOR_LEN)),
            ..r
        })
        .collect();
    (!refs.is_empty()).then_some(refs)
}

/// The chat held here that a link's hash names: the very chat whose
/// `fleet_key` it is, as an alert names one; else the one the tapped message's
/// `linked` refs give, else the chat of that conversation, else one any other
/// message's refs give, newest first. Of a session's copies the live one
/// opens, then the one in the fewest places around it, then the first, as the
/// server chooses (`vendetta_app_wire::conversation::opened`); the copy in the
/// place the link was written in is the server's to say, in `linked`. A chat
/// with no `conversation` is one links don't name, or not yet: the server says.
pub fn topic_of(state: &State, hash: &str, linked: &[wire::Ref]) -> Option<String> {
    let hash = hash.to_ascii_lowercase();
    let held = |name: fn(&Topic) -> Option<&String>| {
        let named = state.topics.values().filter(|t| name(t) == Some(&hash));
        named
            .min_by_key(|t| {
                let exited = t.state == AgentState::Exited;
                let around = [t.sandbox.is_some(), t.worker.is_some(), t.shared.is_some()];
                (exited, around.into_iter().filter(|is| *is).count(), &t.id)
            })
            .map(|t| t.id.clone())
    };
    let named = |refs: &[wire::Ref]| {
        refs.iter()
            .find(|r| {
                r.topic
                    .as_ref()
                    .is_some_and(|t| state.topics.contains_key(t))
                    && parse(&r.link).is_some_and(|n| n.hash == hash)
            })
            .and_then(|r| r.topic.clone())
    };
    if let Some(topic) = held(|t| t.conversation.as_ref().and(t.fleet_key.as_ref()))
        .or_else(|| named(linked))
        .or_else(|| held(|t| t.conversation.as_ref()))
    {
        return Some(topic);
    }
    let mut linking: Vec<_> = state
        .messages
        .values()
        .flatten()
        .filter(|m| m.refs.is_some())
        .collect();
    linking.sort_by_key(|m| std::cmp::Reverse(m.ts));
    linking
        .into_iter()
        .find_map(|m| named(m.refs.as_deref().unwrap_or_default()))
}

/// The message a reply's anchor names in a chat: the newest carrying it, else
/// the newest final reply without one whose text gives it.
pub fn reply(state: &State, topic: Option<&str>, anchor: &str) -> Option<String> {
    let anchor = anchor.to_ascii_lowercase();
    let messages = state.messages.get(&key(topic))?;
    messages
        .iter()
        .rev()
        .find(|m| {
            m.anchor
                .as_ref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&anchor))
        })
        .or_else(|| {
            messages.iter().rev().find(|m| {
                m.anchor.is_none()
                    && m.is_final()
                    && !m.text.trim().is_empty()
                    && reply_anchor(&m.text) == anchor
            })
        })
        .map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const HASH: &str = "0123456789abcdef0123456789abcdef";
    const ANCHOR: &str = "89abcdef01234567";

    #[test]
    fn links_name_a_chat_or_one_reply_in_it() {
        let reply = Some(Reference {
            hash: HASH.into(),
            anchor: Some(ANCHOR.into()),
        });
        assert_eq!(
            parse(&format!("vendetta://conversation/{HASH}/reply/{ANCHOR}")),
            reply
        );
        assert_eq!(
            parse(&format!(
                " VENDETTA://Conversation/{}/Reply/{ANCHOR} ",
                HASH.to_uppercase()
            )),
            reply
        );
        // A trailing slash is taken and a query ignored.
        assert_eq!(
            parse(&format!(
                "vendetta://conversation/{HASH}/reply/{ANCHOR}/?from=share"
            )),
            reply
        );
        assert_eq!(
            parse(&format!("vendetta://conversation/{HASH}/")).map(|r| r.hash),
            Some(HASH.into())
        );
        assert_eq!(
            link(reply.as_ref().unwrap()),
            format!("vendetta://conversation/{HASH}/reply/{ANCHOR}")
        );
        for bad in [
            format!("vendetta://conversation/{}", &HASH[1..]),
            format!("vendetta://conversation/{HASH}/reply/abc"),
            format!("vendetta://conversation/{HASH}/reply/{ANCHOR}0"),
            format!("vendetta://conversation/{HASH}/other/{ANCHOR}"),
            "https://example.com".into(),
        ] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
        assert_eq!(
            of_parts(HASH, Some("nope")),
            Some(Reference {
                hash: HASH.into(),
                anchor: None
            })
        );
        assert_eq!(of_parts("abc", None), None);
    }

    fn state(frames: &[Value]) -> State {
        let mut chat = crate::chat::Chat::new();
        for frame in frames {
            chat.apply(frame);
        }
        chat.state
    }

    fn message(id: &str, topic: &str, ts: u64, extra: Value) -> Value {
        let mut m = json!({"id": id, "topic": topic, "from": "agent", "ts": ts, "kind": "text", "text": "Done", "format": "markdown"});
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        m
    }

    #[test]
    fn a_reference_finds_its_chat_and_reply_among_those_held() {
        let other = "fedcba9876543210fedcba9876543210";
        let link = format!("vendetta://conversation/{HASH}");
        let topic = |id: &str, conversation: Option<&str>| {
            json!({"id": id, "title": id, "state": "idle", "group": "g", "master": false, "manager": false,
                   "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false,
                   "reload_pending": false, "conversation": conversation})
        };
        let topics = json!([topic("t1", None), topic("t2", Some(other))]);
        let state = state(&[
            json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d1", "features": {}, "groups": [],
                   "root_read": "0", "queues": [], "older": [], "topics": topics, "messages": [
                message("1", "t2", 1, json!({"refs": [{"link": link, "topic": "gone"}]})),
                message("2", "t2", 2, json!({"refs": [{"link": link, "topic": "t1"}]})),
                message("3", "t1", 3, json!({"anchor": ANCHOR})),
                message("4", "t1", 4, json!({"text": "Later"})),
                message("5", "t1", 5, json!({})),
            ]}),
        ]);
        let refs = |topic: &str| {
            vec![wire::Ref {
                link: link.clone(),
                topic: Some(topic.into()),
                anchor: None,
            }]
        };
        assert_eq!(topic_of(&state, HASH, &refs("t2")).as_deref(), Some("t2"));
        // A chat not held here is passed over for one another message names.
        assert_eq!(topic_of(&state, HASH, &refs("gone")).as_deref(), Some("t1"));
        assert_eq!(topic_of(&state, other, &[]).as_deref(), Some("t2"));
        assert_eq!(topic_of(&state, &"1".repeat(32), &[]), None);
        assert_eq!(
            reply(&state, Some("t1"), &ANCHOR.to_uppercase()).as_deref(),
            Some("3")
        );
        // One kept from before anchors, by its text.
        assert_eq!(
            reply(&state, Some("t1"), &reply_anchor("Later")).as_deref(),
            Some("4")
        );
        assert_eq!(reply(&state, Some("t1"), &"0".repeat(16)), None);
    }

    #[test]
    fn of_a_sessions_copies_the_live_then_the_nearest_opens() {
        let topic = |id: &str, state: &str, extra: Value| {
            let mut topic = json!({"id": id, "title": id, "state": state, "group": "g", "master": false,
                "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
                "ephemeral": false, "reload_pending": false, "conversation": HASH});
            let extra = extra.as_object().unwrap().clone();
            topic.as_object_mut().unwrap().extend(extra);
            topic
        };
        let boxed = json!({"sandbox": {"name": "shop", "state": "running"}});
        let away = json!({"sandbox": {"name": "shop", "state": "running"},
            "worker": {"id": "00112233aabbccdd", "name": "arch"}});
        let opened = |topics: Value| {
            let state = state(&[
                json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d1",
                "features": {}, "groups": [], "root_read": "0", "queues": [], "older": [],
                "topics": topics, "messages": []}),
            ]);
            topic_of(&state, HASH, &[])
        };
        let host = topic("t3", "idle", json!({}));
        let (away, boxed) = (topic("t1", "idle", away), topic("t2", "idle", boxed));
        assert_eq!(opened(json!([away, boxed, host])).as_deref(), Some("t3"));
        assert_eq!(opened(json!([away, boxed])).as_deref(), Some("t2"));
        let ended = topic("t0", "exited", json!({}));
        assert_eq!(opened(json!([ended, away])).as_deref(), Some("t1"));
        let twin = topic("t4", "idle", json!({}));
        assert_eq!(opened(json!([twin, host])).as_deref(), Some("t3"));
    }

    /// An alert names its agent's own chat by `fleet_key`: that very copy opens
    /// from the chats held, though another is live or nearer, or a message's
    /// refs say otherwise.
    #[test]
    fn a_fleet_key_opens_its_own_chat_among_a_sessions_copies() {
        let topic = |id: &str, state: &str, fleet_key: &str, sandbox: Value| {
            json!({"id": id, "title": id, "state": state, "group": "g", "master": false,
                "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
                "ephemeral": false, "reload_pending": false, "conversation": HASH,
                "fleet_key": fleet_key, "sandbox": sandbox})
        };
        let (host, boxed) = ("a".repeat(32), "b".repeat(32));
        let shop = json!({"name": "shop", "state": "running"});
        let state = state(&[
            json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d1",
            "features": {}, "groups": [], "root_read": "0", "queues": [], "older": [],
            "topics": [topic("t1", "idle", &host, Value::Null), topic("t2", "exited", &boxed, shop)],
            "messages": []}),
        ]);
        let open = |hash: &str| topic_of(&state, hash, &[]);
        assert_eq!(open(&host).as_deref(), Some("t1"));
        assert_eq!(open(&boxed.to_uppercase()).as_deref(), Some("t2"));
        // Links' shared hash still opens the live copy.
        assert_eq!(open(HASH).as_deref(), Some("t1"));
        let linked = [wire::Ref {
            link: format!("vendetta://conversation/{boxed}"),
            topic: Some("t1".into()),
            anchor: None,
        }];
        assert_eq!(topic_of(&state, &boxed, &linked).as_deref(), Some("t2"));
        assert_eq!(open(&"c".repeat(32)), None);
    }

    /// A chat links don't name, as one whose process key named another
    /// conversation first, is opened by none.
    #[test]
    fn a_chat_without_a_conversation_is_opened_by_no_link() {
        let state = state(&[
            json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d1",
            "features": {}, "groups": [], "root_read": "0", "queues": [], "older": [],
            "topics": [{"id": "t1", "title": "t1", "state": "idle", "group": "g", "master": false,
                "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
                "ephemeral": false, "reload_pending": false, "fleet_key": HASH}],
            "messages": []}),
        ]);
        assert_eq!(topic_of(&state, HASH, &[]), None);
    }
}
