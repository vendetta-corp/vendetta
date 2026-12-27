//! Persistent messaging state (`State`), atomic checkpoint file (`StateFile`), validation, and repair.

use super::{
    DashboardPage, Destination, HistoryCursor, MAX_PROJECTS, MAX_QUESTION_MENUS, MAX_STATE_BYTES,
    MAX_TOPICS, NOFOLLOW, NONBLOCK, NoticeIntent, Pending, ProjectGroup, Router, SpokenReceipt,
    StatusReceipt, Topic, Transport, UpdateClaim, album, chats, cursors, idle_timeout, owed,
    recovery, sandboxes, secrets, session_wizard, writes,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use vendetta_protocol::ProviderId;

/// Scope invariants checked against persisted messaging state.
pub(super) struct StateScope<'a> {
    pub(super) platform: &'a str,
    pub(super) account: &'a str,
    pub(super) owner: &'a str,
    pub(super) groups_projects: bool,
    pub(super) opens_chats: bool,
    pub(super) status_root: Option<&'a Destination>,
}

/// Versioned metadata, including immutable launch profiles; never prompts or opaque Control handles.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub(super) version: u8,
    pub(super) platform: String,
    pub(super) account: String,
    pub(super) owner: String,
    #[cfg(feature = "testing")]
    pub offset: Option<i64>,
    #[cfg(not(feature = "testing"))]
    pub(crate) offset: Option<i64>,
    #[serde(default)]
    pub(super) projects: Vec<ProjectGroup>,
    #[serde(default)]
    pub(super) history: Vec<HistoryCursor>,
    pub(super) update: Option<UpdateClaim>,
    #[cfg(feature = "testing")]
    pub notices: Vec<NoticeIntent>,
    #[cfg(not(feature = "testing"))]
    pub(crate) notices: Vec<NoticeIntent>,
    #[cfg(feature = "testing")]
    pub topics: Vec<Topic>,
    #[cfg(not(feature = "testing"))]
    pub(crate) topics: Vec<Topic>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub dashboard: Vec<DashboardPage>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) dashboard: Vec<DashboardPage>,
    #[serde(default)]
    pub(super) session_launches: Vec<session_wizard::Launch>,
    #[serde(default)]
    pub(super) session_receipts: Vec<session_wizard::Receipt>,
    #[serde(default)]
    pub(super) session_draft: Option<Destination>,
    #[serde(default)]
    pub(super) albums: Vec<album::Receipt>,
    #[serde(default)]
    pub(super) idle_stops: Vec<idle_timeout::Stop>,
    #[serde(default)]
    pub(super) held_inputs: Vec<idle_timeout::HeldReceipt>,
    /// Messages on their way to their workers: ids alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) owed: Vec<owed::Owed>,
    /// Marked sends being transcribed: never their audio or transcripts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) spoken: Vec<SpokenReceipt>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) idle_observations: BTreeMap<String, idle_timeout::Observation>,
    /// Secret requests' cards on screen: which message shows which request,
    /// never its reason or command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) secret_cards: Vec<secrets::SecretMenu>,
    /// The owner's messages that wait for their agent: IDs, never text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) waiting: Vec<super::receipts::Followed>,
    /// Which write of this file it is: its cursors file applies only to the
    /// write it names (`cursors.rs`).
    #[serde(default)]
    pub(super) generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) len: u64,
    pub(super) mtime: i64,
    pub(super) mtime_ns: i64,
    pub(super) ctime: i64,
    pub(super) ctime_ns: i64,
}

impl From<&fs::Metadata> for Stamp {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_ns: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_ns: meta.ctime_nsec(),
        }
    }
}

pub struct StateFile {
    pub(super) path: PathBuf,
    /// Its writes, synced at once or soon after (`writes.rs`).
    pub(super) disk: writes::Disk,
    /// What the file on disk holds, so a save that changes only a few topics
    /// writes the small cursors file alone (`cursors.rs`).
    pub(super) written: cursors::Written,
    #[cfg(feature = "testing")]
    pub broken: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) broken: bool,
    /// Writes of the state file or its cursors file, for tests that count them.
    #[cfg(test)]
    pub(crate) writes: usize,
}

impl StateFile {
    pub(super) fn open(path: PathBuf) -> Result<(Self, Option<State>)> {
        Self::open_with_revision(path, None)
    }

    pub(super) fn open_with_revision(
        path: PathBuf,
        revision: Option<&mut String>,
    ) -> Result<(Self, Option<State>)> {
        ensure!(
            path.is_absolute() && path.file_name().is_some(),
            "Messaging state path must be an absolute file path"
        );
        let parent = path
            .parent()
            .context("Messaging state has no parent directory")?;
        for ancestor in parent.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(meta) => ensure!(
                    meta.is_dir() && !meta.file_type().is_symlink(),
                    "Messaging state directory must not follow symlinks"
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => bail!("Cannot inspect messaging state directory"),
            }
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .context("Cannot create messaging state directory")?;
        private_directory(parent)?;
        let mut store = Self {
            disk: writes::Disk::new(path.clone(), None),
            path,
            written: cursors::Written::default(),
            broken: false,
            #[cfg(test)]
            writes: 0,
        };
        let Some(mut file) = store.existing()? else {
            return Ok((store, None));
        };
        let meta = file.metadata()?;
        let mut raw = Vec::new();
        Read::by_ref(&mut file)
            .take(MAX_STATE_BYTES + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() as u64 <= MAX_STATE_BYTES,
            "Messaging state exceeds size limit"
        );
        let mut state: State = serde_json::from_slice(&raw).map_err(|_| {
            anyhow::anyhow!("Messaging state is corrupt or incompatible; it was not overwritten")
        })?;
        store.disk = writes::Disk::new(store.path.clone(), Some(Stamp::from(&meta)));
        store.written = cursors::Written::loaded(&raw, &mut state, false)?;
        let cursors = store.apply_cursors(&mut state)?;
        if let Some(revision) = revision {
            *revision = match cursors {
                Some(cursors) => recovery::revision(&[raw.as_slice(), &cursors].concat()),
                None => recovery::revision(&raw),
            };
        }
        Ok((store, Some(state)))
    }

    pub(super) fn existing(&self) -> Result<Option<File>> {
        private_file(&self.path)
    }

    /// Writes `state`: synced before it returns when `durable`, else soon after.
    pub(crate) fn save(&mut self, state: &mut State, durable: bool) -> Result<()> {
        ensure!(
            !self.broken,
            "Messaging state persistence is disabled after a write failure"
        );
        let result = self.save_inner(state, durable);
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    /// Waits for the syncs so far.
    pub(crate) fn flush(&mut self) -> Result<()> {
        let result = self.disk.flush();
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    pub(super) fn save_inner(&mut self, state: &mut State, durable: bool) -> Result<()> {
        if let Some(cursors) = self.written.cursors_only(state)? {
            return self.save_cursors(cursors, durable);
        }
        state.generation = self.written.generation + 1;
        let raw = serde_json::to_vec(&*state)?;
        ensure!(
            raw.len() as u64 <= MAX_STATE_BYTES,
            "Messaging state exceeds size limit"
        );
        self.write(&self.path.clone(), &raw, durable)?;
        self.written = cursors::Written::loaded(&raw, state, true)?;
        Ok(())
    }

    /// Writes `raw` to `target` atomically, never over a state file that
    /// changed since this router read or wrote it: synced now, or soon.
    pub(super) fn write(&mut self, target: &Path, raw: &[u8], durable: bool) -> Result<()> {
        #[cfg(test)]
        {
            self.writes += 1;
        }
        if durable {
            self.disk.write_now(target, raw)
        } else {
            self.disk.write_later(target, raw)
        }
    }
}

/// A private, owned, bounded regular file, or none.
pub(super) fn private_file(path: &Path) -> Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => bail!("Cannot safely open messaging state; it was not overwritten"),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == vendetta_protocol_rt::process::uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= MAX_STATE_BYTES,
        "Messaging state must be a private, owned, bounded regular file"
    );
    Ok(Some(file))
}

pub(super) fn private_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.uid() == vendetta_protocol_rt::process::uid()
            && meta.mode() & 0o077 == 0,
        "Messaging state directory must be private and owned by you, not a symlink"
    );
    Ok(())
}

/// Past any checksum of a reply: one not known only gives the reply up, and keeps its chat.
const MAX_FINGERPRINT: usize = 8192;
pub(super) fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
pub(super) fn valid_destination(destination: &Destination) -> bool {
    bounded(&destination.channel, 256)
        && destination
            .thread
            .as_deref()
            .is_none_or(|thread| bounded(thread, 256))
        && destination
            .group
            .as_deref()
            .is_none_or(|group| destination.thread.is_some() && bounded(group, 256))
}

impl Topic {
    /// A deleted topic is never routed again, and a conversation revived
    /// later gets a new one: where its transcript was read to, and its last
    /// delivered final, only weigh on every save of the state.
    pub(crate) fn forget_delivery(&mut self) {
        self.cursor = None;
        self.final_reference = None;
    }

    /// Its chat is of `agent`'s conversation from now on: links made for the
    /// one it was of never open it.
    pub(crate) fn hold(&mut self, agent: &super::Agent) {
        self.conversation_key.clone_from(&agent.conversation_key);
        self.early_keys.clone_from(&agent.early_keys);
        self.process_key_spent = agent.process_key_spent;
    }

    /// Its chat goes on as another conversation's, read from the start.
    pub(crate) fn start_over(&mut self) {
        self.forget_delivery();
        self.supported = None;
        self.progress.clear();
    }
}

impl State {
    /// The state as it loads: topics out of step never keep the rest from
    /// loading. A delivered final's reference follows its topic's key, or is
    /// cleared when it names another conversation; a retired twin sharing a
    /// live topic's key goes; records naming no topic of theirs, or a chat no
    /// topic holds, go; each topic the checks fail on goes; and if the state
    /// still fails, the one topic whose removal lets the rest load goes. Each
    /// is logged. A deleted topic forgets its delivery ([`Topic::forget_delivery`]).
    pub(crate) fn repaired(mut self, transport: &dyn Transport) -> Result<Self> {
        let platform = self.platform.clone();
        for topic in &mut self.topics {
            if topic.deleted && topic.pending.is_none() {
                topic.forget_delivery();
            }
            let Some(reference) = &topic.final_reference else {
                continue;
            };
            let own = reference.validate().is_ok() && reference.provider == topic.provider;
            if own
                && sandboxes::final_conversation(reference).as_deref()
                    == Some(topic.conversation_key.as_str())
            {
                continue;
            }
            let moved = own
                .then(|| sandboxes::final_for_key(reference, &topic.conversation_key))
                .flatten();
            let hash = vendetta_protocol::reference::key_hash(&topic.conversation_key);
            let what = if moved.is_some() {
                "follows its key"
            } else {
                "was cleared"
            };
            eprintln!("{platform} messaging: conversation {hash}'s delivered final {what}");
            topic.final_reference = moved;
        }
        for key in self.drop_retired() {
            let hash = vendetta_protocol::reference::key_hash(&key);
            eprintln!(
                "{platform} messaging: dropped conversation {hash}'s retired topic, which shared its key"
            );
        }
        self.drop_orphan_idle_records();
        self.drop_unbound(transport);
        // Each topic the checks fail on goes, with what names its chat, until
        // the checks pass or fail on no topic.
        let error = loop {
            let failing = Cell::new(None);
            let Err(error) = self.validate_at(transport, &failing) else {
                return Ok(self);
            };
            let Some(index) = failing.get() else {
                break error;
            };
            let topic = self.topics.remove(index);
            self.drop_orphan_idle_records();
            self.drop_unbound(transport);
            let hash = vendetta_protocol::reference::key_hash(&topic.conversation_key);
            eprintln!(
                "{platform} messaging: dropped conversation {hash}'s topic, which kept the state from loading: {error:#}"
            );
        };
        // The rest of the state as it would load without one topic: the first
        // whose removal lets it load goes.
        let whole = serde_json::to_value(&self)?;
        for (index, topic) in self.topics.iter().enumerate() {
            let mut value = whole.clone();
            if let Some(topics) = value.get_mut("topics").and_then(Value::as_array_mut) {
                topics.remove(index);
            }
            let Ok(mut rest) = serde_json::from_value::<State>(value) else {
                continue;
            };
            rest.drop_orphan_idle_records();
            rest.drop_unbound(transport);
            if rest.validate(transport).is_ok() {
                let hash = vendetta_protocol::reference::key_hash(&topic.conversation_key);
                eprintln!(
                    "{platform} messaging: dropped conversation {hash}'s topic, which kept the state from loading: {error:#}"
                );
                return Ok(rest);
            }
        }
        Err(error)
    }

    /// What names a chat no topic holds, as one whose share ended or whose
    /// conversation has a new chat, goes: its read position, and where chats
    /// are grouped a notice or an update left uncertain there.
    fn drop_unbound(&mut self, transport: &dyn Transport) {
        let topics = &self.topics;
        let bound = |destination: &Destination| {
            destination.thread.is_none()
                || topics
                    .iter()
                    .any(|topic| topic.destination.as_ref() == Some(destination))
        };
        let named = self.history.len() + self.notices.len();
        self.history.retain(|cursor| bound(&cursor.destination));
        if transport.capabilities().groups_projects {
            self.notices.retain(|notice| bound(&notice.destination));
            self.update.take_if(|update| !bound(&update.destination));
        }
        let gone = named - self.history.len() - self.notices.len();
        if gone > 0 {
            let platform = &self.platform;
            eprintln!("{platform} messaging: dropped {gone} records of chats that are gone");
        }
    }

    /// A retired topic of a conversation (deleted, superseded, settled) whose
    /// key another topic now holds goes, as the conversation has a chat again:
    /// no two topics share a key. Returns the keys of the topics dropped.
    pub(crate) fn drop_retired(&mut self) -> Vec<String> {
        let retired = |topic: &Topic| topic.deleted && topic.superseded && topic.pending.is_none();
        // Each key's holder: a topic not retired before a retired one, else the first.
        let mut holders: HashMap<&str, usize> = HashMap::new();
        for (index, topic) in self.topics.iter().enumerate() {
            let held = holders.entry(&topic.conversation_key).or_insert(index);
            if retired(&self.topics[*held]) && !retired(topic) {
                *held = index;
            }
        }
        let keep: Vec<bool> = self
            .topics
            .iter()
            .enumerate()
            .map(|(index, topic)| {
                !retired(topic) || holders[topic.conversation_key.as_str()] == index
            })
            .collect();
        let mut dropped = Vec::new();
        let mut index = 0;
        self.topics.retain(|topic| {
            let kept = keep[index];
            index += 1;
            if !kept {
                dropped.push(topic.conversation_key.clone());
            }
            kept
        });
        dropped
    }

    pub(crate) fn validate(&self, transport: &dyn Transport) -> Result<()> {
        self.validate_at(transport, &Cell::new(None))
    }

    /// As [`State::validate`]; when a topic fails it, `failing` names it.
    pub(super) fn validate_at(
        &self,
        transport: &dyn Transport,
        failing: &Cell<Option<usize>>,
    ) -> Result<()> {
        let caps = transport.capabilities();
        let status_root = transport.status_root();
        self.validate_scope_at(
            StateScope {
                platform: transport.platform(),
                account: transport.account(),
                owner: transport.owner(),
                groups_projects: caps.groups_projects,
                opens_chats: caps.opens_chats,
                status_root: status_root.as_ref(),
            },
            failing,
        )
    }

    pub(super) fn validate_scope(
        &self,
        platform: &str,
        account: &str,
        owner: &str,
        groups_projects: bool,
        opens_chats: bool,
        status_root: Option<&Destination>,
    ) -> Result<()> {
        self.validate_scope_at(
            StateScope {
                platform,
                account,
                owner,
                groups_projects,
                opens_chats,
                status_root,
            },
            &Cell::new(None),
        )
    }

    /// The state's checks; `failing` is the topic being checked when one fails.
    pub(super) fn validate_scope_at(
        &self,
        scope: StateScope<'_>,
        failing: &Cell<Option<usize>>,
    ) -> Result<()> {
        let StateScope {
            platform,
            account,
            owner,
            groups_projects,
            opens_chats,
            status_root,
        } = scope;
        self.validate_sessions()?;
        Router::validate_albums(self)?;
        self.validate_idle_stops()?;
        ensure!(
            self.version == 1
                && self.platform == platform
                && self.account == account
                && self.owner == owner
                && bounded(&self.platform, 64)
                && bounded(&self.account, 256)
                && bounded(&self.owner, 256),
            "Messaging state scope/version mismatch; it was not overwritten"
        );
        ensure!(
            self.offset.is_none_or(|offset| offset >= 0)
                && self.topics.len() <= MAX_TOPICS
                && self.projects.len() <= MAX_PROJECTS
                && (groups_projects || self.projects.is_empty()),
            "Invalid messaging state limits"
        );
        ensure!(
            self.dashboard.len() <= MAX_TOPICS * 4,
            "Too many dashboard receipts"
        );
        let valid_receipt = |receipt: &StatusReceipt| {
            receipt
                .message_id
                .as_deref()
                .is_none_or(|id| bounded(id, 256))
                && !(receipt.creating && receipt.message_id.is_some())
                && receipt.retry_after_ms.is_none_or(|after| after >= 0)
                && !(receipt.creating && receipt.retry_after_ms.is_some())
        };
        for page in &self.dashboard {
            ensure!(
                valid_destination(&page.destination)
                    && page.destination.thread.is_none()
                    && valid_receipt(&page.receipt),
                "Invalid dashboard receipt"
            );
            if let Some(root) = status_root {
                ensure!(&page.destination == root, "Dashboard destination changed");
            }
        }
        for (index, topic) in self.topics.iter().enumerate() {
            failing.set(Some(index));
            if let Some(reference) = &topic.final_reference {
                reference.validate()?;
                ensure!(
                    reference.provider == topic.provider
                        && sandboxes::final_conversation(reference).as_deref()
                            == Some(topic.conversation_key.as_str()),
                    "Invalid delivered final identity"
                );
            }
            ensure!(
                topic.card.as_ref().is_none_or(valid_receipt)
                    && topic
                        .latest_reply
                        .as_deref()
                        .is_none_or(|id| bounded(id, 256))
                    && topic.project.len() <= 8192
                    && topic.title.len() <= 8192
                    && chats::valid_receipts(&topic.replies)
                    && topic.control.as_ref().is_none_or(|control| {
                        bounded(&control.process_key, 8192)
                            && control.token.len() == 32
                            && control
                                .token
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    }),
                "Invalid status identity metadata"
            );
        }
        failing.set(None);
        let mut projects = HashSet::new();
        let mut groups = HashSet::new();
        for group in &self.projects {
            ensure!(
                bounded(&group.project, 8192)
                    && group.name.len() <= 8192
                    && projects.insert(&group.project)
                    && group
                        .id
                        .as_deref()
                        .is_none_or(|id| { bounded(id, 256) && groups.insert(id) }),
                "Invalid or duplicate project group"
            );
        }
        let valid_destination = |destination: &Destination| {
            valid_destination(destination)
                && if groups_projects && destination.thread.is_some() {
                    // A chat the platform opened is in the platform's own group, which the
                    // project list may lack (a peer started under another project's name).
                    destination
                        .group
                        .as_deref()
                        .is_some_and(|id| groups.contains(id) || opens_chats)
                } else {
                    destination.group.is_none()
                }
        };
        let mut keys = HashSet::new();
        let mut destinations = HashMap::new();
        if let Some(update) = &self.update {
            ensure!(
                update.sequence >= 0
                    && valid_destination(&update.destination)
                    && self.offset.is_some_and(|offset| offset > update.sequence),
                "Invalid pending messaging update"
            );
        }
        ensure!(self.valid_owed(), "Invalid messages on their way");
        ensure!(
            self.notices.len() <= MAX_TOPICS + 1,
            "Too many unresolved notices"
        );
        let mut notice_destinations = HashSet::new();
        for notice in &self.notices {
            ensure!(
                valid_destination(&notice.destination)
                    && notice.chunk <= 65536
                    && notice_destinations
                        .insert((&notice.destination.channel, &notice.destination.thread)),
                "Invalid pending messaging notice"
            );
        }
        for (index, topic) in self.topics.iter().enumerate() {
            failing.set(Some(index));
            ensure!(
                ProviderId::valid(&topic.provider)
                    && bounded(&topic.conversation_key, 8192)
                    && bounded(&topic.process_key, 8192)
                    && (topic.session_known || topic.conversation_key == topic.process_key)
                    && keys.insert(&topic.conversation_key)
                    && bounded(&topic.name, 512)
                    && topic.name.encode_utf16().count() <= 128
                    && topic
                        .cursor
                        .as_ref()
                        .is_none_or(|cursor| cursor.len() <= 8192),
                "Invalid or duplicate agent topic metadata"
            );
            ensure!(
                topic.rename_after_ms.is_none_or(|after| after >= 0)
                    && topic.rename.as_ref().is_none_or(|intent| {
                        topic.destination.is_some()
                            && intent.name.as_deref().is_none_or(|name| {
                                bounded(name, 512) && name.encode_utf16().count() <= 128
                            })
                    }),
                "Invalid cosmetic rename checkpoint"
            );
            ensure!(
                topic.question_id.as_ref().is_none_or(|id| id.len() == 32
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))),
                "Invalid question announcement identity"
            );
            ensure!(
                topic.question_menus.len() <= MAX_QUESTION_MENUS
                    && topic.question_menus.iter().all(|id| bounded(id, 256)),
                "Invalid question menu receipts"
            );
            if let Some(running) = &topic.running {
                ensure!(
                    bounded(&running.process_key, 8192)
                        && running.turn_id.as_deref().is_none_or(|id| bounded(id, 256))
                        && running
                            .message_id
                            .as_deref()
                            .is_none_or(|id| bounded(id, 256))
                        && running.additional_message_ids.len() <= 65536
                        && (running.additional_message_ids.is_empty()
                            || running.message_id.is_some())
                        && running
                            .additional_message_ids
                            .iter()
                            .all(|id| bounded(id, 256))
                        && running
                            .message_id
                            .iter()
                            .chain(&running.additional_message_ids)
                            .collect::<HashSet<_>>()
                            .len()
                            == usize::from(running.message_id.is_some())
                                + running.additional_message_ids.len()
                        && (running.uncertain || running.message_id.is_some()),
                    "Invalid running-message checkpoint"
                );
            }
            if let Some(retired) = &topic.retired_input {
                ensure!(
                    bounded(&retired.process_key, 8192)
                        && retired.sequence >= 0
                        && self.offset.is_some_and(|offset| retired.sequence < offset),
                    "Invalid retired input checkpoint"
                );
            }
            recovery::validate_receipt(self, topic)?;
            match &topic.destination {
                Some(destination) => ensure!(
                    valid_destination(destination)
                        && (destination.thread.is_some()
                            || (crate::owner_chat(&self.platform)
                                && self
                                    .root_session_binding(destination, &topic.conversation_key)))
                        && destinations
                            .insert((&destination.channel, &destination.thread), destination)
                            .is_none(),
                    "Invalid or duplicate messaging destination"
                ),
                None => ensure!(
                    matches!(topic.pending, Some(Pending::Create))
                        || topic.deleted
                        || recovery::quarantined_create(topic),
                    "Unbound topic lacks its creation intent"
                ),
            }
            let mut messages = HashSet::new();
            ensure!(
                topic.progress.len() <= 64 && (topic.progress.is_empty() || topic.cursor.is_some()),
                "Invalid reply progress"
            );
            for progress in &topic.progress {
                ensure!(
                    bounded(&progress.message_id, 256)
                        && messages.insert(&progress.message_id)
                        && progress.chunks <= progress.total_chunks
                        && progress.total_chunks <= 65536
                        && bounded(&progress.fingerprint, MAX_FINGERPRINT)
                        && progress.listed <= progress.chunks
                        && progress.footer.len() <= MAX_FINGERPRINT,
                    "Invalid reply chunk progress"
                );
            }
            match &topic.pending {
                Some(
                    Pending::Input { sequence }
                    | Pending::Interrupt { sequence }
                    | Pending::Terminate { sequence, .. }
                    | Pending::DeleteTopic { sequence },
                ) => {
                    ensure!(*sequence >= 0, "Invalid mutation update sequence")
                }
                Some(Pending::Resume {
                    sequence,
                    previous_process,
                }) => ensure!(
                    *sequence >= 0 && bounded(previous_process, 8192),
                    "Invalid resume checkpoint"
                ),
                Some(Pending::ConversationReset {
                    sequence,
                    project,
                    master: _,
                    session,
                    window,
                    pane,
                    candidate,
                }) => ensure!(
                    crate::owner_chat(&self.platform)
                        && ProviderId::valid(&topic.provider)
                        && topic.session_known
                        && !topic.closed
                        && !topic.closing
                        && !topic.deleted
                        && !topic.superseded
                        && *sequence >= 0
                        && self.offset.is_some_and(|offset| offset > *sequence)
                        && bounded(project, 8192)
                        && bounded(session, 256)
                        && bounded(window, 256)
                        && bounded(pane, 256)
                        && vendetta_protocol::key_provider(&topic.process_key)
                            .is_some_and(|provider| provider == topic.provider)
                        && candidate.as_deref().is_none_or(|key| {
                            bounded(key, 8192)
                                && key != topic.conversation_key
                                && key != topic.process_key
                        }),
                    "Invalid conversation reset checkpoint"
                ),
                Some(Pending::Reply {
                    message_id,
                    chunk,
                    started_ms,
                }) => ensure!(
                    bounded(message_id, 256)
                        && *chunk <= 65536
                        && started_ms.is_none_or(|started| started > 0),
                    "Invalid pending reply"
                ),
                _ => {}
            }
        }
        failing.set(None);
        if groups_projects {
            let bound_destination = |destination: &Destination| {
                destination.thread.is_none()
                    || destinations
                        .get(&(&destination.channel, &destination.thread))
                        .is_some_and(|bound| **bound == *destination)
            };
            ensure!(
                self.update
                    .as_ref()
                    .is_none_or(|update| { bound_destination(&update.destination) })
                    && self
                        .notices
                        .iter()
                        .all(|notice| bound_destination(&notice.destination)),
                "Unbound or mismatched project conversation destination"
            );
        }
        ensure!(
            self.history.len() <= MAX_TOPICS + 1,
            "Too many history cursors"
        );
        let mut history_destinations = HashSet::new();
        for cursor in &self.history {
            let destination = (&cursor.destination.channel, &cursor.destination.thread);
            ensure!(
                cursor.message_id > 0
                    && valid_destination(&cursor.destination)
                    && history_destinations.insert(destination)
                    && (cursor.destination.thread.is_none()
                        || destinations
                            .get(&destination)
                            .is_some_and(|bound| { **bound == cursor.destination })),
                "Invalid or duplicate history cursor"
            );
        }
        ensure!(
            self.history
                .iter()
                .filter(|cursor| cursor.destination.thread.is_none())
                .count()
                <= 1,
            "Multiple root history cursors"
        );
        Ok(())
    }
}
