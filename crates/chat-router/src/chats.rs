//! What the router tells its transport about its bound chats (the
//! conversation each shows, whether its agent is muted, and whether it is
//! kept from auto-delete or when that deletes it), `/mute`, `/unmute`,
//! `/keep`, and `/unkeep`, and references rewritten for transports whose
//! clients cannot open `vendetta://` links.

use super::{Agent, Router, Topic, bounded};
use crate::{Chat, Destination};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use vendetta_protocol::reference::{self, Reference};

/// How long a mute or keep made here stands against listings that do not
/// show it yet.
const MUTE_SETTLE: Duration = Duration::from_secs(15);
/// The newest final replies remembered per chat, for links to them.
const MAX_REPLY_RECEIPTS: usize = 64;
/// How long whether an unlisted exited conversation can continue stands
/// before it is read again: a transcript removed meanwhile is rare, and a
/// send finds it at once.
const ENDED_RECHECK: Duration = Duration::from_secs(10 * 60);
/// The same for one a worker that did not answer may still hold.
pub(super) const UNHEARD_RECHECK: Duration = Duration::from_secs(60);
/// The most conversations one read asks about.
const MAX_ENDED_READ: usize = 256;

#[derive(Default)]
pub(super) struct Chats {
    /// What the transport was last told.
    told: Option<Vec<Chat>>,
    /// How often something it is told of changed ([`Router::chats_changed`]).
    changes: u64,
    /// What it was told stands while [`Self::changes`] is this, until then.
    pub(super) stands: Option<(u64, Instant)>,
    /// Mutes made here, by conversation, until listings agree.
    made: HashMap<String, (bool, Instant)>,
    /// Keeps made here, by conversation, until listings agree.
    kept: HashMap<String, (bool, Instant)>,
    /// Exited conversations no listing names: why each can't continue
    /// (`None`: it can, or that is not known), and when to read it again.
    pub(super) ended: HashMap<String, (Option<&'static str>, Instant)>,
    /// Those a pass had no room to read yet ([`MAX_ENDED_READ`]).
    pub(super) unread: HashSet<String>,
    /// Those of [`Self::ended`] that the last answer said were deleted on another
    /// worker, or whose worker the owner removed ([`Router::drop_deleted`]).
    pub(super) deleted: HashSet<String>,
}

/// Why a conversation that its whole history lacks can't continue.
const SAVED_GONE: &str = "This conversation can't continue: its saved conversation is gone. Delete it or start a new chat";

/// What a listing says of a conversation's chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Flags {
    pub(crate) muted: bool,
    pub(crate) kept: bool,
    /// It goes once idle.
    pub(crate) ephemeral: bool,
    /// When auto-delete will remove the conversation.
    pub(crate) deletes_ms: Option<i64>,
    /// The picture drawn for it, a `gen-` blob.
    pub(crate) picture: Option<String>,
    /// The project sandbox it runs in.
    pub(crate) sandbox: Option<crate::app_wire::AgentSandbox>,
    /// Another worker of the coordinator runs it.
    pub(crate) worker: Option<crate::app_wire::TopicWorker>,
    /// This worker lists it, live or in its history, as its own: no other worker runs it.
    pub(crate) local: bool,
    /// The checkout it works in.
    pub(crate) checkout: Option<crate::app_wire::TopicCheckout>,
    /// The project file that declares it.
    pub(crate) declared: Option<crate::app_wire::Declared>,
    /// Another person shares it with this one.
    pub(crate) shared: Option<crate::app_wire::SharedFrom>,
    /// Who this person shares it with.
    pub(crate) shares: Vec<crate::app_wire::ShareTo>,
    /// Its harness provider ID (`claude`, `codex`, `omp`, …).
    pub(crate) provider: String,
    /// It reloads for the admin's new tools once idle.
    pub(crate) reload_pending: bool,
    /// When its native bridge last reported, while it reports no more.
    pub(crate) stale_ms: Option<i64>,
    /// While it is at its usage limit: when that resets, where known.
    pub(crate) limit_resets_ms: Option<i64>,
    /// While it reads running only for background work its ended turn left.
    pub(crate) background: Option<vendetta_protocol::agent::BackgroundWork>,
    /// While it runs a turn: when the turn began.
    pub(crate) turn_started_ms: Option<i64>,
    /// Its harness's permission mode.
    pub(crate) permission_mode: Option<String>,
    /// When a Stop reached its agent, which has not exited since.
    pub(crate) stopping_ms: Option<i64>,
    /// Its agent runs an older build of its harness than a launch starts now.
    pub(crate) stale_build: Option<vendetta_protocol::StaleBuild>,
    /// It is the Master's.
    pub(crate) master: bool,
    /// Its managers' conversations, oldest first.
    pub(crate) managers: Vec<String>,
}

/// A chat flag the owner sets from a chat: `/mute` and `/unmute`, or
/// `/keep` and `/unkeep`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flag {
    Mute,
    Keep,
}

impl Flag {
    pub(crate) fn word(self, on: bool) -> &'static str {
        match (self, on) {
            (Flag::Mute, true) => "mute",
            (Flag::Mute, false) => "unmute",
            (Flag::Keep, true) => "keep",
            (Flag::Keep, false) => "unkeep",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Flag::Mute => "mute_agents",
            Flag::Keep => "keep_agents",
        }
    }

    fn field(self) -> &'static str {
        match self {
            Flag::Mute => "muted",
            Flag::Keep => "kept",
        }
    }

    fn refused(self, on: bool) -> &'static str {
        match (self, on) {
            (Flag::Mute, true) => "This agent could not be muted",
            (Flag::Mute, false) => "This agent could not be unmuted",
            (Flag::Keep, true) => "This conversation could not be kept",
            (Flag::Keep, false) => "This conversation could not stop being kept",
        }
    }

    fn done(self, on: bool) -> &'static str {
        match (self, on) {
            (Flag::Mute, true) => {
                "Muted: this agent's messages no longer notify you, except its alerts. /unmute undoes it."
            }
            (Flag::Mute, false) => "Unmuted: this agent's messages notify you again.",
            (Flag::Keep, true) => {
                "Kept: auto-delete never removes this conversation. /unkeep undoes it."
            }
            (Flag::Keep, false) => {
                "No longer kept: with auto-delete on, this conversation goes once it has been stopped long enough."
            }
        }
    }
}

/// Where a final reply's first message went, by its reference anchor.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplyReceipt {
    pub(crate) anchor: String,
    pub(crate) message_id: String,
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

/// A flag made here while listings still disagree, else what they list.
/// A made flag the listing shows, or one past settling, is settled.
fn standing(
    made: &HashMap<String, (bool, Instant)>,
    key: &str,
    listed: bool,
    now: Instant,
    settled: &mut Vec<String>,
) -> bool {
    match made.get(key) {
        Some((made, at)) if *made != listed && now.duration_since(*at) < MUTE_SETTLE => *made,
        Some(_) => {
            settled.push(key.to_owned());
            listed
        }
        None => listed,
    }
}

impl Router {
    /// Tells the transport its bound chats after any change: live agents'
    /// flags from `agents`, or a listing read since, exited ones' from
    /// history. A failed history read changes nothing this time.
    pub(super) fn sync_chats(&mut self, agents: &[Agent]) {
        // Counted before anything is read: what changes from here on, also by
        // an event these reads take, has it worked out again.
        let changes = self.chats.changes;
        let stands = self.chats.stands.take();
        if stands.is_some_and(|(at, until)| at == changes && Instant::now() < until) {
            self.chats.stands = stands;
            return;
        }
        let held = self.held_agents();
        let agents = held.as_deref().unwrap_or(agents);
        let exited = if self
            .state
            .topics
            .iter()
            .any(|topic| bound(topic) && listing(agents, topic).is_none())
        {
            match self.history_flags() {
                Some(flags) => flags,
                None => return,
            }
        } else {
            HashMap::new()
        };
        self.follow_early_keys(agents, !exited.is_empty());
        let ended = self.ended_chats(agents, &exited);
        let deletions = self.waiting_deletions();
        let now = Instant::now();
        let (mut settled_mutes, mut settled_keeps) = (Vec::new(), Vec::new());
        let mut chats = Vec::new();
        for topic in self.state.topics.iter().filter(|topic| bound(topic)) {
            let key = &topic.conversation_key;
            let listed = listing(agents, topic).map_or_else(
                || exited.get(key).cloned().unwrap_or_default(),
                |agent| Flags {
                    muted: agent.muted,
                    kept: agent.kept,
                    ephemeral: agent.ephemeral,
                    deletes_ms: agent.deletes_ms,
                    picture: agent.picture.clone(),
                    sandbox: agent
                        .sandbox
                        .as_ref()
                        .and_then(crate::app_wire::sandbox_from_info),
                    worker: agent
                        .worker
                        .as_ref()
                        .and_then(crate::app_wire::worker_from_info),
                    local: agent.worker.is_none(),
                    checkout: agent.checkout.as_ref().and_then(|checkout| {
                        crate::app_wire::checkout_from_ref(
                            checkout,
                            &agent.branch,
                            &agent.cwd.to_string_lossy(),
                        )
                    }),
                    declared: agent
                        .declared
                        .as_ref()
                        .map(crate::app_wire::declared_from_info),
                    shared: agent.shared.as_ref().map(crate::app_wire::shared_from_info),
                    shares: agent
                        .shares
                        .iter()
                        .map(crate::app_wire::share_from_given)
                        .collect(),
                    reload_pending: agent.reload_pending(),
                    stale_ms: agent.bridge_stale_ms,
                    limit_resets_ms: agent.limit_resets_ms,
                    background: agent.background,
                    turn_started_ms: agent.turn_started_ms,
                    permission_mode: agent.permission_mode.clone(),
                    stopping_ms: agent.stopping_ms,
                    stale_build: agent.stale_build.clone(),
                    master: self.is_master(agent),
                    managers: agent.managers.clone(),
                    provider: agent.provider.to_string(),
                },
            );
            let muted = standing(&self.chats.made, key, listed.muted, now, &mut settled_mutes);
            let kept = standing(&self.chats.kept, key, listed.kept, now, &mut settled_keeps);
            chats.push(Chat {
                destination: topic.destination.clone().expect("bound"),
                conversation_key: key.clone(),
                early_keys: topic.early_keys.clone(),
                process_key_spent: topic.process_key_spent,
                muted,
                kept,
                // Keeping ends being ephemeral.
                ephemeral: listed.ephemeral && !kept,
                // A kept conversation is never auto-deleted.
                deletes_ms: listed.deletes_ms.filter(|_| !kept),
                picture: listed.picture,
                sandbox: listed.sandbox,
                worker: listed.worker,
                local: listed.local,
                checkout: listed.checkout,
                declared: listed.declared,
                shared: listed.shared,
                shares: listed.shares,
                reload_pending: listed.reload_pending,
                stale_ms: listed.stale_ms,
                limit_resets_ms: listed.limit_resets_ms,
                background: listed.background,
                turn_started_ms: listed.turn_started_ms,
                permission_mode: listed.permission_mode,
                stopping_ms: listed.stopping_ms,
                stale_build: listed.stale_build,
                deletion: deletions.get(key).cloned(),
                master: listed.master,
                managers: listed.managers,
                ended: ended.get(key).map(|why| (*why).to_owned()),
                provider: if listed.provider.is_empty() {
                    topic.provider.clone()
                } else {
                    listed.provider
                },
            });
        }
        self.person_notes.set_shared(
            chats
                .iter()
                .filter(|chat| chat.shared.is_some() || !chat.shares.is_empty())
                .map(|chat| chat.conversation_key.clone())
                .collect(),
        );
        for key in settled_mutes {
            self.chats.made.remove(&key);
        }
        for key in settled_keeps {
            self.chats.kept.remove(&key);
        }
        for made in [&mut self.chats.made, &mut self.chats.kept] {
            made.retain(|_, (_, at)| now.duration_since(*at) < MUTE_SETTLE);
        }
        if self.chats.told.as_ref() != Some(&chats) {
            if !self.commit_or_skip() {
                return;
            }
            self.transport.unrecorded().set_chats(&chats);
            self.chats.told = Some(chats);
        }
        // A flag made here settles by time, and a read may be left over.
        let unsettled = !self.chats.made.is_empty()
            || !self.chats.kept.is_empty()
            || !self.chats.unread.is_empty();
        if !unsettled && self.listings_held() {
            let again = self.chats.ended.values().map(|(_, again)| *again).min();
            self.chats.stands = Some((changes, again.unwrap_or(now + ENDED_RECHECK)));
        }
    }

    /// Something [`Self::sync_chats`] reads changed.
    pub(super) fn chats_changed(&mut self) {
        self.chats.changes += 1;
    }

    /// Each chat's early keys as the worker lists them, from the history too
    /// with `exited`. One it lists none for, as once it dropped its oldest,
    /// keeps what it had, but for a key that is spent since.
    fn follow_early_keys(&mut self, agents: &[Agent], exited: bool) {
        let (early, left) = if exited {
            self.history_early()
        } else {
            Default::default()
        };
        let live: HashMap<&str, &Agent> = agents
            .iter()
            .map(|agent| (agent.conversation_key.as_str(), agent))
            .collect();
        let spent: HashSet<&str> = agents
            .iter()
            .filter(|agent| agent.process_key_spent)
            .map(|agent| agent.process_key.as_str())
            .collect();
        // One that ended is adopted by nobody.
        for (key, early) in early
            .iter()
            .filter(|(key, _)| !live.contains_key(key.as_str()))
        {
            if let Err(error) = self.follow_moved(key, early) {
                eprintln!("Chat of a moved agent: {error:#}");
            }
        }
        let mut changed = false;
        for topic in &mut self.state.topics {
            let agent = live.get(topic.conversation_key.as_str());
            let listed = agent
                .map(|agent| &agent.early_keys)
                .or_else(|| early.get(&topic.conversation_key));
            let mut keys = listed
                .filter(|keys| !keys.is_empty())
                .unwrap_or(&topic.early_keys)
                .clone();
            keys.retain(|key| !spent.contains(key.as_str()) && !left.contains(key));
            let own = agent.map_or(topic.process_key_spent, |agent| agent.process_key_spent);
            if topic.early_keys != keys || topic.process_key_spent != own {
                topic.early_keys = keys;
                topic.process_key_spent = own;
                changed = true;
            }
        }
        // Unsaved, the next listing gives them again.
        if changed && let Err(error) = self.save() {
            eprintln!("Early agent keys: {error:#}");
        }
    }

    /// Why each bound exited chat the listings leave out can't continue, by
    /// conversation: those its worker's history no longer resumes, each worker's
    /// read together, each again after [`ENDED_RECHECK`], or [`UNHEARD_RECHECK`].
    /// A person's or sandbox's is theirs to say; a worker that did not answer
    /// changes nothing.
    fn ended_chats(
        &mut self,
        agents: &[Agent],
        listed: &HashMap<String, Flags>,
    ) -> HashMap<String, &'static str> {
        use vendetta_protocol::{on_its_worker, worker_identity};
        let unlisted: HashSet<String> = self
            .state
            .topics
            .iter()
            .filter(|topic| {
                let key = &topic.conversation_key;
                let own = on_its_worker(key);
                bound(topic)
                    && !listed.contains_key(key)
                    && listing(agents, topic).is_none()
                    && vendetta_protocol::sandbox_identity(own).is_none()
                    && vendetta_protocol::peer_identity(own).is_none()
            })
            .map(|topic| topic.conversation_key.clone())
            .collect();
        self.chats.ended.retain(|key, _| unlisted.contains(key));
        self.chats.deleted.retain(|key| unlisted.contains(key));
        let now = Instant::now();
        let due = unlisted.iter().filter(|key| {
            self.chats
                .ended
                .get(*key)
                .is_none_or(|(_, again)| now >= *again)
        });
        let mut by_worker: HashMap<Option<&str>, Vec<&String>> = HashMap::new();
        for key in due.take(MAX_ENDED_READ) {
            let worker = worker_identity(key).map(|(worker, _)| worker);
            by_worker.entry(worker).or_default().push(key);
        }
        let by_worker: Vec<(Option<String>, Vec<String>)> = by_worker
            .into_iter()
            .map(|(worker, keys)| {
                let keys = keys.into_iter().cloned().collect();
                (worker.map(str::to_owned), keys)
            })
            .collect();
        for (worker, keys) in by_worker {
            self.read_ended(worker.as_deref(), &keys);
        }
        let ended = &self.chats.ended;
        let unread = unlisted
            .into_iter()
            .filter(|key| !ended.contains_key(key))
            .collect();
        self.chats.unread = unread;
        self.chats
            .ended
            .iter()
            .filter_map(|(key, (why, _))| Some((key.clone(), (*why)?)))
            .collect()
    }

    /// Asks `worker`'s history of its conversations `keys`, whose chats no
    /// listing has. This answer alone says which were deleted: an earlier one
    /// is forgotten, also when none comes.
    fn read_ended(&mut self, worker: Option<&str>, keys: &[String]) {
        let history = (worker.is_none() || self.worker_away(&keys[0]).is_none())
            .then(|| {
                self.call(
                    "list_history",
                    json!({"conversation_keys": keys, "limit": 2000}),
                )
                .ok()
            })
            .flatten();
        let entries = history
            .as_ref()
            .and_then(|history| history["entries"].as_array());
        let resumes: HashSet<&str> = entries
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["conversation_key"].as_str())
            // Every worker is asked for one that names none.
            .map(|key| worker.map_or_else(|| vendetta_protocol::on_its_worker(key), |_| key))
            .collect();
        let deleted: HashSet<&str> = history
            .iter()
            .filter_map(|history| history["deleted"].as_array())
            .flatten()
            .filter_map(|deleted| deleted["conversation_key"].as_str())
            .collect();
        let whole = entries.is_some()
            && history
                .as_ref()
                .is_some_and(|history| history["incomplete"] != true);
        let now = Instant::now();
        for key in keys {
            self.chats.deleted.remove(key);
            let (why, after) = if resumes.contains(key.as_str()) {
                (None, ENDED_RECHECK)
            } else if whole {
                if worker.is_some() && deleted.contains(key.as_str()) {
                    self.chats.deleted.insert(key.clone());
                }
                (Some(SAVED_GONE), ENDED_RECHECK)
            } else {
                let before = self.chats.ended.get(key).and_then(|(why, _)| *why);
                (before, UNHEARD_RECHECK)
            };
            self.chats.ended.insert(key.clone(), (why, now + after));
        }
        self.chats_changed();
    }

    /// The sentence `ended_chats` last found for conversation `key`.
    pub(super) fn ended_already(&self, key: &str) -> Option<&'static str> {
        self.chats.ended.get(key).and_then(|(why, _)| *why)
    }

    /// Deletes the chats of conversations deleted on their own worker, or whose
    /// worker was removed: nobody else tells this one, or it was off then. One
    /// with something uncertain or waiting stays until that is settled, and one
    /// with a reply the owner has not read, or a message of theirs not sent yet,
    /// until that is read or gone. As that can take days, and it may have run
    /// again since, its worker is asked once more right before.
    pub(super) fn drop_deleted(&mut self) -> Result<()> {
        // An interrupted update is told first.
        if self.chats.deleted.is_empty() || self.state.update.is_some() {
            return Ok(());
        }
        let mut by_worker: HashMap<String, Vec<String>> = HashMap::new();
        for index in self.droppable().into_iter().take(MAX_ENDED_READ) {
            let key = &self.state.topics[index].conversation_key;
            if let Some((worker, _)) = vendetta_protocol::worker_identity(key) {
                let keys = by_worker.entry(worker.to_owned()).or_default();
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
        for (worker, keys) in by_worker {
            self.read_ended(Some(&worker), &keys);
            for index in self.droppable() {
                if keys.contains(&self.state.topics[index].conversation_key) {
                    self.delete_bound_topic(index, 0)?;
                }
            }
        }
        Ok(())
    }

    /// The topics of [`Chats::deleted`] whose chats nothing holds back.
    fn droppable(&self) -> Vec<usize> {
        (0..self.state.topics.len())
            .filter(|&index| {
                let topic = &self.state.topics[index];
                bound(topic)
                    && self.chats.deleted.contains(&topic.conversation_key)
                    && !self.busy(index)
                    && !(topic.destination.as_ref())
                        .is_some_and(|destination| self.transport.owner_not_done(destination))
            })
            .collect()
    }

    /// Why a conversation its history no longer resumes can't continue, said
    /// plainly: what the person can do from here.
    pub(super) fn ended_sentence(&self, process_key: &str) -> &'static str {
        let gone = self.control.process_gone(process_key);
        match (gone.gone, gone.project_removed) {
            (true, true) => {
                "This conversation's project was removed; delete it or start a new chat"
            }
            _ => SAVED_GONE,
        }
    }

    /// `/mute`, `/unmute`, `/keep`, and `/unkeep` in an agent's chat: the
    /// worker's `mute_agents` or `keep_agents` for its conversation, at once
    /// in this transport.
    pub(super) fn flag_command(
        &mut self,
        destination: &Destination,
        flag: Flag,
        on: bool,
    ) -> Result<()> {
        let word = flag.word(on);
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
        if let Err(error) = self.call(flag.method(), json!({"agents": [key], flag.field(): on})) {
            return self.notice(
                destination,
                &format!("{} ({}).", flag.refused(on), crate::diagnostic(&error)),
            );
        }
        let made = match flag {
            Flag::Mute => &mut self.chats.made,
            Flag::Keep => &mut self.chats.kept,
        };
        made.insert(key, (on, Instant::now()));
        self.chats_changed();
        if let Ok(agents) = self.discover_observed() {
            self.sync_chats(&agents);
        }
        self.notice(destination, flag.done(on))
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

    /// Text with each pull request a listed agent's current change has
    /// followed by that change's link ([`crate::references::with_changes`]).
    pub(super) fn change_links<'a>(&self, text: &'a str) -> Cow<'a, str> {
        use vendetta_protocol::agent::{CHANGE, CHANGE_PR};
        let changes: Vec<(String, String)> = self
            .handles
            .values()
            .flat_map(|agent| agent.annotations.values())
            .filter_map(|keys| {
                let pull = keys.get(CHANGE_PR)?.as_str()?;
                let change = keys.get(CHANGE)?.as_str()?;
                change
                    .starts_with("vendetta://page/")
                    .then(|| (pull.to_owned(), change.to_owned()))
            })
            .collect();
        crate::references::with_changes(text, &changes)
    }

    /// Text with its references pointed where this transport can open them;
    /// unchanged for one whose clients open them themselves.
    pub(super) fn outbound_references<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.transport.capabilities().native_references || !text.contains("://") {
            return Cow::Borrowed(text);
        }
        crate::references::rewrite(text, |reference| self.reference_target(reference))
    }

    /// The referenced chat or reply's message here, else the web client's
    /// deep link, else the referenced chat here.
    pub(super) fn reference_target(&self, wanted: &Reference) -> Option<String> {
        let topic = reference::opened(
            self.state
                .topics
                .iter()
                .rev()
                .filter(|topic| {
                    let own = self.fleet_id.as_deref();
                    let early = topic.early_keys.iter().map(String::as_str);
                    bound(topic)
                        && reference::link_keys(
                            &topic.conversation_key,
                            early,
                            topic.process_key_spent,
                        )
                        .any(|key| reference::names_here(key, own, &wanted.hash))
                })
                .map(|topic| {
                    let live = self
                        .handles
                        .values()
                        .any(|agent| agent.conversation_key == topic.conversation_key);
                    (topic, topic.conversation_key.as_str(), live)
                }),
            None,
        );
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
        if let Some(web) = &self.web {
            return Some(web.conversation(wanted));
        }
        destination.and_then(|destination| self.transport.status_link(destination, None))
    }
}
