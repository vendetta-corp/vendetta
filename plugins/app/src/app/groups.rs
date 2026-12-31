//! The group chats (docs/app-protocol.md, "Group chats"): each is a chat of its own here, made from
//! what the worker lists, with its messages in the log alone. The router knows none of them.

use super::{live_log::KeptChat, *};
use std::borrow::Cow;
use vendetta_protocol::{
    logged_key,
    rpc::{
        group_chats::{GroupChat, HARNESS, OutOfUse},
        groups::{Place, TurnWait},
    },
};

/// What a chat keeps of the group it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GroupRecord {
    /// As it was last listed: shown while who keeps it is away, as after a restart.
    pub chat: GroupChat,
    /// The place of the newest row looked at for what is unread; none before the first look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<u64>,
}

pub(crate) struct Groups {
    /// Who keeps the groups can't be reached.
    away: bool,
    /// The ids of those that the last list lacked while it was not whole.
    missing: HashSet<String>,
    /// Counts the groups put and dropped by an owner's action, and the sends that found nobody: a
    /// list asked for before is older.
    pub(crate) changes: u64,
    /// The newest reply looked at, by chat.
    replied: HashMap<String, u64>,
    /// Until when a group that could not take a message takes none, by its id.
    resting: HashMap<String, Instant>,
    /// Where the files are that went ahead of a message the group has not taken yet, by its id, and
    /// when the first did.
    attached: HashMap<String, (Instant, Vec<String>)>,
}

/// Who keeps the groups has a file that went ahead for a day. A message its device cancelled is
/// never heard of again. `VENDETTA_TEST_GROUP_FILES_MS` in a test.
const ATTACHED: Duration = Duration::from_secs(24 * 60 * 60);

impl Groups {
    /// The files that went ahead of the message `id`, in its order.
    pub(crate) fn attached(&self, id: &str) -> Vec<String> {
        let files = self.attached.get(id).map(|(_, files)| files.clone());
        files.unwrap_or_default()
    }

    /// `files` are the first of the message `id`, all that went so far. Its own stay however old
    /// they are: who keeps the groups refuses what it has no more, and all go anew.
    pub(crate) fn attach(&mut self, id: &str, files: &[String]) {
        let kept = vendetta_protocol::timer("GROUP_FILES", ATTACHED);
        self.attached
            .retain(|of, (since, _)| of == id || since.elapsed() < kept);
        let new = || (Instant::now(), Vec::new());
        let (_, known) = self.attached.entry(id.to_owned()).or_insert_with(new);
        *known = files.to_vec();
    }

    /// Whether any had gone.
    pub(crate) fn detach(&mut self, id: &str) -> bool {
        self.attached.remove(id).is_some()
    }
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            // Until they are first heard of.
            away: true,
            missing: HashSet::new(),
            changes: 0,
            replied: HashMap::new(),
            resting: HashMap::new(),
            attached: HashMap::new(),
        }
    }
}

/// How the groups stand with who keeps them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Listed {
    /// No groups here: the switch is off.
    Off,
    /// They can't be reached now.
    Away,
    All(Vec<GroupChat>),
    /// Those kept by the coordinator are missing.
    Part(Vec<GroupChat>),
}

/// A row of a group, as its unread are counted.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupRow {
    pub n: u64,
    pub at_ms: i64,
    pub is_reply: bool,
}

/// A chat with rows not looked at yet.
#[derive(Clone, Debug)]
pub(crate) struct Uncounted {
    pub topic: String,
    pub log: wire::ChatInLog,
    pub counted: u64,
}

impl State {
    /// Whether the devices show the groups.
    pub(crate) fn groups_shown(&self) -> bool {
        self.persisted.groups_shown
    }

    /// The group that `topic` is.
    pub(crate) fn group_chat_of(&self, topic: &str) -> Option<&GroupRecord> {
        self.topic(topic)?.group_chat.as_ref()
    }

    pub(crate) fn group_topic(&self, group: &str) -> Option<String> {
        let mut topics = self.group_topics();
        let topic = topics.find(|(_, record)| record.chat.id == group);
        topic.map(|(meta, _)| meta.id.clone())
    }

    /// Whether who keeps the groups can't be reached.
    pub(crate) fn groups_away(&self) -> bool {
        self.groups.away
    }

    /// Whether the last list lacked groups that may be there.
    pub(crate) fn lacks_groups(&self) -> bool {
        !self.groups.missing.is_empty()
    }

    /// Whether what is written to the group waits on its device.
    pub(crate) fn group_waits(&self, group: &str) -> bool {
        let mut topics = self.group_topics();
        let found = topics.find(|(_, record)| record.chat.id == group);
        found.map_or(self.groups.away, |(_, record)| self.is_away(&record.chat))
    }

    /// Whoever keeps the group can't be reached, or it is on its way to the coordinator.
    fn is_away(&self, group: &GroupChat) -> bool {
        self.groups.away
            || self.groups.missing.contains(&group.id)
            || group.out_of_use == Some(OutOfUse::Joining)
    }

    pub(crate) fn rest_group(&mut self, group: String, rest: Duration) {
        let now = Instant::now();
        self.groups.resting.retain(|_, until| *until > now);
        self.groups.resting.insert(group, now + rest);
    }

    pub(crate) fn group_rests(&self, group: &str) -> bool {
        let until = self.groups.resting.get(group);
        until.is_some_and(|until| *until > Instant::now())
    }

    /// Whether the group takes nothing any more, as it is or by this Vendetta.
    pub(crate) fn group_is_lost(&self, group: &str) -> bool {
        let mut topics = self.group_topics();
        let found = topics.find(|(_, record)| record.chat.id == group);
        let why = found.and_then(|(_, record)| record.chat.out_of_use);
        matches!(
            why,
            Some(OutOfUse::Damaged | OutOfUse::Newer | OutOfUse::HandedOver)
        )
    }

    fn group_topics(&self) -> impl Iterator<Item = (&TopicMeta, &GroupRecord)> {
        let topics = self.persisted.topics.values();
        let topics = topics.filter(|topic| !topic.deleted);
        topics.filter_map(|topic| Some((topic, topic.group_chat.as_ref()?)))
    }

    /// The title of the agent's chat that `conversation` is.
    pub(crate) fn title_of(&self, conversation: &str) -> Option<String> {
        let topic = self.topic(self.chats.get(conversation)?)?;
        Some(self.wire_topic(topic).title)
    }

    /// The conversation a group's rows are kept under.
    pub(super) fn group_key(&self, topic: &str) -> Option<Cow<'_, str>> {
        let group = &self.group_chat_of(topic)?.chat.id;
        Some(Cow::Owned(logged_key(HARNESS, group)))
    }

    /// The chat of the group whose rows are kept under `conversation`.
    pub(crate) fn topic_of_group_key(&self, conversation: &str) -> Option<String> {
        let mut topics = self.group_topics();
        let topic = topics.find(|(_, it)| logged_key(HARNESS, &it.chat.id) == conversation);
        topic.map(|(meta, _)| meta.id.clone())
    }

    /// The group as the devices see it.
    pub(super) fn group_now(&self, meta: &TopicMeta) -> Option<wire::TopicGroup> {
        let group = &meta.group_chat.as_ref()?.chat;
        let members = group.members.iter().map(|member| wire::GroupMember {
            no: member.no,
            name: member.name.clone(),
            topic: (self.chats.get(&member.agent))
                .filter(|topic| self.topic(topic).is_some() && !self.hidden(topic))
                .cloned(),
            harness: member.harness.clone(),
            left: member.left,
            busy: member.busy,
            waits_for: member.waits_for.and_then(word),
            resets_ms: member.resets_ms,
        });
        let asks = group.asks.iter().map(|ask| wire::GroupAsk {
            row: ask.row.cast_unsigned(),
            from: ask.from,
            member: ask.member,
            state: word(ask.state).unwrap_or_default(),
            why: ask.why.and_then(word),
            again: ask.again,
        });
        Some(wire::TopicGroup {
            members: members.collect(),
            asks: asks.collect(),
            sandbox: match &group.place {
                Some(Place::Sandbox { name, .. }) => Some(name.clone()),
                _ => None,
            },
            away: self.is_away(group),
            rests: group.rests.clone(),
            out_of_use: group.out_of_use.and_then(|why| {
                let why = match why {
                    OutOfUse::Damaged => "This group's file is damaged.",
                    OutOfUse::Newer => "A newer Vendetta changed this group. Update to use it.",
                    OutOfUse::Log => "This group's messages can't be read right now.",
                    OutOfUse::HandedOver => {
                        "This computer left the coordinator while it handed this group over."
                    }
                    OutOfUse::Joining => return None,
                };
                Some(why.to_owned())
            }),
        })
    }

    /// Every group shown as the devices see it, to tell what a change around them changed.
    pub(super) fn groups_now(&self) -> HashMap<String, wire::TopicGroup> {
        let topics = self.group_topics().filter(|_| self.groups_shown());
        let now = topics.filter_map(|(meta, _)| Some((meta.id.clone(), self.group_now(meta)?)));
        now.collect()
    }

    /// What a group's members do for it.
    pub(super) fn group_state(record: &GroupRecord) -> TopicState {
        let here = || record.chat.members.iter().filter(|member| !member.left);
        let waits = |on: TurnWait| here().any(|member| member.waits_for == Some(on));
        if waits(TurnWait::Approval) {
            TopicState::Approval
        } else if waits(TurnWait::Question) {
            TopicState::Question
        } else if here().any(|member| member.busy) {
            TopicState::Running
        } else {
            TopicState::Idle
        }
    }

    /// Takes how the groups stand now.
    pub(crate) fn groups_listed(&mut self, listed: Listed) -> Result<()> {
        self.hold_list();
        let taken = self.take_groups(listed);
        self.release_list();
        taken
    }

    fn take_groups(&mut self, listed: Listed) -> Result<()> {
        let shown = match &listed {
            Listed::Off => false,
            // Which way the switch stands is not known.
            Listed::Away => self.groups_shown(),
            Listed::All(_) | Listed::Part(_) => true,
        };
        let turned = self.groups_shown() != shown;
        if turned {
            self.persisted.groups_shown = shown;
            self.save()?;
            if self.group_topics().next().is_some() {
                self.chats_anew();
            }
        }
        let away = listed == Listed::Away;
        let (groups, is_whole) = match listed {
            Listed::All(groups) => (Some(groups), true),
            Listed::Part(groups) => (Some(groups), false),
            Listed::Off | Listed::Away => (None, false),
        };
        let lacks = |groups: &Vec<GroupChat>| {
            let there: HashSet<&str> = groups.iter().map(|group| group.id.as_str()).collect();
            let lacks = self.group_topics();
            let lacks = lacks.filter(|(_, record)| !there.contains(record.chat.id.as_str()));
            lacks
                .map(|(meta, record)| (meta.id.clone(), record.chat.id.clone()))
                .collect()
        };
        let lacks: Option<Vec<(String, String)>> = groups.as_ref().map(lacks);
        let missing = match &lacks {
            Some(lacks) if !is_whole => lacks.iter().map(|(_, group)| group.clone()).collect(),
            Some(_) => HashSet::new(),
            None => self.groups.missing.clone(),
        };
        if self.groups.away != away || self.groups.missing != missing {
            self.groups.away = away;
            self.groups.missing = missing;
            self.emit_groups();
        }
        let (Some(groups), Some(lacks)) = (groups, lacks) else {
            return Ok(());
        };
        for (topic, _) in lacks.iter().filter(|_| is_whole) {
            self.drop_group(topic)?;
        }
        for group in groups {
            self.put_group(group, None)?;
        }
        Ok(())
    }

    fn emit_groups(&mut self) {
        if !self.groups_shown() {
            return;
        }
        let topics: Vec<TopicMeta> = self.group_topics().map(|(meta, _)| meta.clone()).collect();
        for topic in topics {
            self.emit_topic(&topic);
        }
    }

    /// The group just made here: the chat it is.
    pub(crate) fn group_made(&mut self, group: GroupChat) -> Result<String> {
        self.groups.changes += 1;
        // All that is said in it is new.
        self.put_group(group, Some(0))
    }

    /// The owner deleted the group: its chat goes at once.
    pub(crate) fn group_deleted(&mut self, topic: &str) -> Result<()> {
        self.groups.changes += 1;
        self.drop_group(topic)
    }

    fn put_group(&mut self, group: GroupChat, counted: Option<u64>) -> Result<String> {
        if let Some(topic) = self.group_topic(&group.id) {
            let meta = self.persisted.topics.get_mut(&topic).expect("found above");
            let record = meta.group_chat.as_mut().expect("found by it");
            if record.chat != group {
                meta.name.clone_from(&group.title);
                record.chat = group;
                let meta = meta.clone();
                self.save()?;
                self.emit_topic(&meta);
                self.line_moved(&topic);
            }
            return Ok(topic);
        }
        ensure!(
            self.persisted.topics.len() < MAX_TOPICS,
            "App topic limit reached"
        );
        let id = format!("t{}", self.next_id());
        let topic = TopicMeta {
            id: id.clone(),
            name: group.title.clone(),
            group: None,
            created_ms: group.created_ms,
            deleted: false,
            read: 0,
            avatar: None,
            pins: Vec::new(),
            start: None,
            chat: None,
            launch: None,
            fleet_key: None,
            made_for: None,
            worker: None,
            place: None,
            picture: None,
            unread: Vec::new(),
            master: false,
            muted: false,
            snoozed_until_ms: None,
            settled: None,
            pr_settled: None,
            woke_at_ms: None,
            last_active_ms: None,
            group_chat: Some(GroupRecord {
                chat: group,
                counted,
            }),
        };
        self.persisted.topics.insert(id.clone(), topic.clone());
        self.save()?;
        self.emit_topic(&topic);
        self.sync_log(&id);
        // The log may have had it first: what lands from now on is new.
        if counted.is_none()
            && let Some(n) = self.kept_of(&id).map(|kept| kept.n)
        {
            self.counted_to(&id, n);
        }
        self.list_moved();
        Ok(id)
    }

    fn drop_group(&mut self, topic: &str) -> Result<()> {
        let Some(meta) = self.persisted.topics.get_mut(topic) else {
            return Ok(());
        };
        meta.deleted = true;
        // Neither its names nor who was asked what is kept.
        meta.group_chat = None;
        meta.name.clear();
        meta.unread.clear();
        let avatar = meta.avatar.take();
        meta.pins.clear();
        let pages = &mut self.persisted.page_chats;
        pages.retain(|chat| chat.topic.as_deref() != Some(topic));
        self.save()?;
        self.forget_avatar(avatar.as_ref());
        self.groups.replied.remove(topic);
        self.muted.remove(topic);
        self.sync_log(topic);
        self.drop_topic(topic);
        self.list_moved();
        Ok(())
    }

    /// Mutes a group for the apps, or no more: what is said in it then counts as no unread.
    pub(crate) fn mute_group(&mut self, topic: &str, muted: bool) -> Result<()> {
        let meta = (self.persisted.topics.get_mut(topic)).context("Unknown chat")?;
        if meta.muted == muted {
            return Ok(());
        }
        meta.muted = muted;
        let meta = meta.clone();
        match muted {
            true => self.muted.insert(topic.to_owned()),
            false => self.muted.remove(topic),
        };
        self.save()?;
        self.emit_topic(&meta);
        self.line_moved(topic);
        Ok(())
    }

    pub(super) fn muted_groups(&self) -> HashSet<String> {
        let muted = self.group_topics().filter(|(meta, _)| meta.muted);
        muted.map(|(meta, _)| meta.id.clone()).collect()
    }

    /// The groups with rows not looked at yet for what is unread.
    pub(crate) fn uncounted_groups(&mut self) -> Vec<Uncounted> {
        let mut uncounted = Vec::new();
        let mut from_here = Vec::new();
        for (meta, record) in self.group_topics().filter(|_| self.groups_shown()) {
            let Some(kept) = self.kept_of(&meta.id) else {
                continue;
            };
            match record.counted {
                Some(counted) if counted < kept.n => uncounted.push(Uncounted {
                    topic: meta.id.clone(),
                    log: kept.log.clone(),
                    counted,
                }),
                Some(counted) if counted == kept.n => {}
                // Seen for the first time, or its log was lost and began anew.
                _ => from_here.push((meta.id.clone(), kept.n)),
            }
        }
        for (topic, n) in from_here {
            self.counted_to(&topic, n);
            self.place_all_read(&topic);
        }
        uncounted
    }

    fn counted_to(&mut self, topic: &str, n: u64) {
        let meta = self.persisted.topics.get_mut(topic);
        if let Some(record) = meta.and_then(|meta| meta.group_chat.as_mut()) {
            record.counted = Some(n);
            if let Err(error) = self.save() {
                eprintln!("app: how far a group was looked at was not saved: {error:#}");
            }
        }
    }

    /// Counts the replies among a group's new `rows`, in their order, that no device has read.
    pub(crate) fn count_group(&mut self, topic: &str, log: &wire::ChatInLog, rows: &[GroupRow]) {
        let Some(newest) = rows.last() else {
            return;
        };
        if self.topic_log(topic).as_ref() != Some(log) {
            return;
        }
        let read_n = self.row_read_of(topic);
        let muted = self.chat_muted(topic);
        let Some(meta) = self.persisted.topics.get_mut(topic) else {
            return;
        };
        for row in rows.iter().filter(|row| row.is_reply) {
            self.groups.replied.insert(topic.to_owned(), row.n);
            if muted || row.n <= read_n {
                continue;
            }
            // As a message landing then would be named.
            let id = row.at_ms.max(0).cast_unsigned() * 1000 + row.n % 1000;
            let after = meta.unread.last().copied().unwrap_or(0).max(meta.read) + 1;
            meta.unread.push(id.max(after));
        }
        let over = meta.unread.len().saturating_sub(MAX_TOPIC_MESSAGES);
        meta.unread.drain(..over);
        self.counted_to(topic, newest.n);
        self.place_all_read(topic);
        self.line_moved(topic);
    }

    /// What last happened in a group and its newest reply, for the sweep that settles chats.
    pub(super) fn group_seen(&self, topic: &str) -> Option<(Option<String>, Option<String>)> {
        let counted = self.group_chat_of(topic)?.counted;
        let replied = self.groups.replied.get(topic);
        Some((
            counted.map(|n| n.to_string()),
            replied.map(|n| n.to_string()),
        ))
    }

    /// What a list says of a group's newest message: who wrote it, but of the owner's own.
    pub(super) fn group_said(&self, topic: &str, kept: &KeptChat, said: &str) -> Option<String> {
        let group = &self.group_chat_of(topic)?.chat;
        let by = kept.by.filter(|by| *by != wire::GROUP_OWNER)?;
        let member = group.members.iter().find(|member| member.no == by)?;
        Some(format!("{}: {said}", member.name))
    }
}

/// A word of the worker's as the devices get it.
fn word(word: impl Serialize) -> Option<String> {
    let word = serde_json::to_value(word).ok()?;
    word.as_str().map(str::to_owned)
}
