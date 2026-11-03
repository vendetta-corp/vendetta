//! What the router tells its transport about its bound chats (the
//! conversation each shows, and whether its agent is muted), `/mute` and
//! `/unmute`, and references rewritten for transports whose clients cannot
//! open `muxscope://` links.

use super::{Agent, Router, Topic, bounded};
use crate::{Chat, Destination};
use anyhow::Result;
use muxscope_protocol::reference::{self, Reference};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// How long a mute made here stands against listings that do not show it yet.
const MUTE_SETTLE: Duration = Duration::from_secs(15);
/// The newest final replies remembered per chat, for links to them.
const MAX_REPLY_RECEIPTS: usize = 64;

#[derive(Default)]
pub(super) struct Chats {
    /// What the transport was last told.
    told: Option<Vec<Chat>>,
    /// Mutes made here, by conversation, until listings agree.
    made: HashMap<String, (bool, Instant)>,
}

/// Where a final reply's first message went, by its reference anchor.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplyReceipt {
    pub anchor: String,
    pub message_id: String,
}

impl ReplyReceipt {
    pub(super) fn valid(&self) -> bool {
        self.anchor.len() == reference::ANCHOR_LEN
            && self
                .anchor
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && bounded(&self.message_id, 256)
    }
}

pub(super) fn valid_receipts(receipts: &[ReplyReceipt]) -> bool {
    receipts.len() <= MAX_REPLY_RECEIPTS && receipts.iter().all(ReplyReceipt::valid)
}

fn bound(topic: &Topic) -> bool {
    !topic.deleted && !topic.superseded && topic.destination.is_some()
}

fn listing<'a>(agents: &'a [Agent], topic: &Topic) -> Option<&'a Agent> {
    agents.iter().find(|agent| {
        agent.conversation_key == topic.conversation_key || agent.process_key == topic.process_key
    })
}

impl Router {
    /// Tells the transport its bound chats after any change: live agents'
    /// muted flags from `agents`, exited ones' from history. A failed history
    /// read changes nothing this time.
    pub(super) fn sync_chats(&mut self, agents: &[Agent]) {
        let exited = if self
            .state
            .topics
            .iter()
            .any(|topic| bound(topic) && listing(agents, topic).is_none())
        {
            match self.history_muted() {
                Some(muted) => muted,
                None => return,
            }
        } else {
            HashSet::new()
        };
        let now = Instant::now();
        let mut settled = Vec::new();
        let mut chats = Vec::new();
        for topic in self.state.topics.iter().filter(|topic| bound(topic)) {
            let listed = listing(agents, topic).map_or_else(
                || exited.contains(&topic.conversation_key),
                |agent| agent.muted,
            );
            let muted = match self.chats.made.get(&topic.conversation_key) {
                Some((made, at)) if *made != listed && now.duration_since(*at) < MUTE_SETTLE => {
                    *made
                }
                Some(_) => {
                    settled.push(topic.conversation_key.clone());
                    listed
                }
                None => listed,
            };
            chats.push(Chat {
                destination: topic.destination.clone().expect("bound"),
                conversation_key: topic.conversation_key.clone(),
                muted,
            });
        }
        for key in settled {
            self.chats.made.remove(&key);
        }
        self.chats
            .made
            .retain(|_, (_, at)| now.duration_since(*at) < MUTE_SETTLE);
        if self.chats.told.as_ref() != Some(&chats) {
            self.transport.set_chats(&chats);
            self.chats.told = Some(chats);
        }
    }

    /// `/mute` and `/unmute` in an agent's chat: the worker's `mute_agents`
    /// for its conversation, at once in this transport.
    pub(super) fn mute_command(&mut self, destination: &Destination, muted: bool) -> Result<()> {
        let word = if muted { "mute" } else { "unmute" };
        let key = self
            .state
            .topics
            .iter()
            .find(|topic| {
                topic.destination.as_ref() == Some(destination)
                    && !topic.deleted
                    && !topic.superseded
            })
            .map(|topic| topic.conversation_key.clone());
        let Some(key) = key else {
            return self.notice(
                destination,
                &format!("Use /{word} inside an agent's topic. Nothing was changed."),
            );
        };
        if let Err(error) = self.call("mute_agents", json!({"agents": [key], "muted": muted})) {
            return self.notice(
                destination,
                &format!(
                    "This agent could not be {word}d ({}).",
                    crate::diagnostic(&error)
                ),
            );
        }
        self.chats.made.insert(key, (muted, Instant::now()));
        if let Ok(agents) = self.discover_observed() {
            self.sync_chats(&agents);
        }
        self.notice(
            destination,
            if muted {
                "Muted: this agent's messages no longer notify you, except its alerts. /unmute undoes it."
            } else {
                "Unmuted: this agent's messages notify you again."
            },
        )
    }

    /// Records where a final reply's first message went, so references to it
    /// can link there.
    pub(super) fn remember_reply(&mut self, index: usize, anchor: &str, message_id: &str) {
        let receipt = ReplyReceipt {
            anchor: anchor.to_owned(),
            message_id: message_id.to_owned(),
        };
        if !receipt.valid() {
            return;
        }
        let replies = &mut self.state.topics[index].replies;
        replies.retain(|reply| reply.anchor != anchor);
        replies.push(receipt);
        let excess = replies.len().saturating_sub(MAX_REPLY_RECEIPTS);
        replies.drain(..excess);
    }

    /// Text with its references pointed where this transport can open them;
    /// unchanged for one whose clients open them themselves.
    pub(super) fn outbound_references<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.transport.native_references() || !text.contains("://") {
            return Cow::Borrowed(text);
        }
        crate::references::rewrite(text, |reference| self.reference_target(reference))
    }

    /// The referenced chat or reply's message here, else the web client's
    /// deep link, else the referenced chat here.
    fn reference_target(&self, wanted: &Reference) -> Option<String> {
        let topic = self.state.topics.iter().rev().find(|topic| {
            bound(topic) && reference::conversation_hash(&topic.conversation_key) == wanted.hash
        });
        let destination = topic.and_then(|topic| topic.destination.as_ref());
        if let (Some(topic), Some(destination)) = (topic, destination) {
            let here = match &wanted.anchor {
                None => self.transport.status_link(destination, None),
                Some(anchor) => topic
                    .replies
                    .iter()
                    .find(|reply| reply.anchor == *anchor)
                    .and_then(|reply| {
                        self.transport
                            .status_link(destination, Some(&reply.message_id))
                    }),
            };
            if here.is_some() {
                return here;
            }
        }
        if let Some(link) = self
            .web_url
            .as_deref()
            .and_then(|url| reference::web_link(url, wanted))
        {
            return Some(link);
        }
        destination.and_then(|destination| self.transport.status_link(destination, None))
    }
}
