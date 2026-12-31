//! The group chats (docs/app-protocol.md, "Group chats"): each is a chat of its own here, made from
//! what the worker lists, with its messages in the log alone. The router knows none of them.

use super::{live_log::KeptChat, reads::notify_group, *};
use std::borrow::Cow;
use vendetta_protocol::{
    logged_key,
    rpc::{
        group_chats::{GroupChat, HARNESS, OutOfUse},
        group_people::{PersonAskEnd, PersonGroup, PersonMemberIs},
        groups::{Place, TurnWait},
    },
};

/// A group as it was last listed: shown while who keeps it is away, as after a restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Group {
    /// The owner's.
    Chat(GroupChat),
    /// One of the host's that this person is in: all that they are told of it.
    Person(PersonGroup),
}

impl Group {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Chat(group) => &group.id,
            Self::Person(group) => &group.id,
        }
    }

    pub(crate) fn title(&self) -> &str {
        match self {
            Self::Chat(group) => &group.title,
            Self::Person(group) => &group.title,
        }
    }

    fn created_ms(&self) -> i64 {
        match self {
            Self::Chat(group) => group.created_ms,
            // Nobody tells them.
            Self::Person(_) => vendetta_protocol::now_ms().cast_signed(),
        }
    }

    /// Its number of who reads it here.
    pub(crate) fn you(&self) -> u32 {
        match self {
            Self::Chat(_) => wire::GROUP_OWNER,
            Self::Person(group) => group.you,
        }
    }

    /// What it calls `no`, as the reader is told.
    pub(crate) fn name_of(&self, no: u32) -> Option<&str> {
        let name = match self {
            Self::Chat(group) => {
                let members = group.members.iter().map(|it| (it.no, &it.name));
                let people = group.people.iter().map(|it| (it.no, &it.name));
                members.chain(people).find(|(of, _)| *of == no)
            }
            Self::Person(_) if no == wire::GROUP_OWNER => return Some("The owner"),
            Self::Person(group) => {
                let members = group.members.iter().map(|it| (it.no, &it.name));
                let people = group.people.iter().map(|it| (it.no, &it.name));
                members.chain(people).find(|(of, _)| *of == no)
            }
        };
        name.map(|(_, name)| name.as_str())
    }
}

/// What a chat keeps of the group it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct GroupRecord {
    #[serde(flatten)]
    pub group: Group,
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
    All {
        groups: Vec<Group>,
        /// Not all could be read: one that is missing is not gone.
        partial: bool,
    },
}

#[cfg(test)]
impl Listed {
    /// All of the owner's.
    pub(crate) fn owners(groups: Vec<GroupChat>) -> Self {
        Self::All {
            groups: groups.into_iter().map(Group::Chat).collect(),
            partial: false,
        }
    }
}

/// A row of a group, as its unread are counted.
#[derive(Clone, Debug)]
pub(crate) struct GroupRow {
    pub n: u64,
    pub at_ms: i64,
    /// A reply, or what another person wrote.
    pub counts: bool,
    /// Who names or answers a person in it, whose devices are told so, and whether it is an answer.
    pub to_you: Option<(String, bool)>,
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
        let topic = topics.find(|(_, record)| record.group.id() == group);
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
        let found = topics.find(|(_, record)| record.group.id() == group);
        found.map_or(self.groups.away, |(_, record)| match &record.group {
            Group::Chat(group) => self.is_away(group),
            Group::Person(group) => self.is_missing(&group.id),
        })
    }

    /// Whoever keeps the group can't be reached, or it is on its way to the coordinator.
    fn is_away(&self, group: &GroupChat) -> bool {
        self.is_missing(&group.id) || group.out_of_use == Some(OutOfUse::Joining)
    }

    fn is_missing(&self, group: &str) -> bool {
        self.groups.away || self.groups.missing.contains(group)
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
        let found = topics.find(|(_, record)| record.group.id() == group);
        let why = found.and_then(|(_, record)| match &record.group {
            Group::Chat(group) => group.out_of_use,
            Group::Person(_) => None,
        });
        matches!(
            why,
            Some(OutOfUse::Damaged | OutOfUse::Newer | OutOfUse::HandedOver)
        )
    }

    /// Those of the host that this person is in, with their logs once they were read.
    pub(crate) fn host_groups(&self) -> Vec<PersonGroup> {
        let groups = self.group_topics().filter(|_| self.groups_shown());
        let groups = groups.filter_map(|(_, record)| match &record.group {
            Group::Chat(_) => None,
            Group::Person(group) => Some(group.clone()),
        });
        groups.collect()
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
        let group = self.group_chat_of(topic)?.group.id();
        Some(Cow::Owned(logged_key(HARNESS, group)))
    }

    /// The chat of the group whose rows are kept under `conversation`.
    pub(crate) fn topic_of_group_key(&self, conversation: &str) -> Option<String> {
        let mut topics = self.group_topics();
        let topic = topics.find(|(_, it)| logged_key(HARNESS, it.group.id()) == conversation);
        topic.map(|(meta, _)| meta.id.clone())
    }

    /// The group as the devices see it.
    pub(super) fn group_now(&self, meta: &TopicMeta) -> Option<wire::TopicGroup> {
        Some(match &meta.group_chat.as_ref()?.group {
            Group::Chat(group) => self.owners_now(group),
            Group::Person(group) => self.persons_now(group),
        })
    }

    fn owners_now(&self, group: &GroupChat) -> wire::TopicGroup {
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
        let people = group.people.iter().map(|person| wire::GroupPerson {
            no: person.no,
            name: person.name.clone(),
            person: (self
                .own_id()
                .is_none_or(|own| person.worker.is_empty() || own == person.worker))
            .then(|| person.person.clone()),
            left: person.left,
        });
        let there = group.members.iter().filter(|member| !member.left);
        let shares = there.filter_map(|member| self.shares.get(self.chats.get(&member.agent)?));
        let mut read_by: Vec<String> = shares.flatten().map(|to| to.name.clone()).collect();
        read_by.sort_unstable();
        read_by.dedup();
        wire::TopicGroup {
            you: wire::GROUP_OWNER,
            members: members.collect(),
            people: people.collect(),
            asks: asks.collect(),
            sandbox: match &group.place {
                Some(Place::Sandbox { name, .. }) => Some(name.clone()),
                _ => None,
            },
            read_by,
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
        }
    }

    fn persons_now(&self, group: &PersonGroup) -> wire::TopicGroup {
        let members = group.members.iter().map(|member| wire::GroupMember {
            no: member.no,
            name: member.name.clone(),
            busy: member.state != PersonMemberIs::Rests,
            waits_for: match member.state {
                PersonMemberIs::Waits => Some("turn".to_owned()),
                PersonMemberIs::WaitsForOwner => Some("owner".to_owned()),
                PersonMemberIs::Rests | PersonMemberIs::Works => None,
            },
            ..Default::default()
        });
        let people = group.people.iter().map(|person| wire::GroupPerson {
            no: person.no,
            name: person.name.clone(),
            ..Default::default()
        });
        let asks = group.asks.iter().map(|ask| wire::GroupAsk {
            row: ask.row.cast_unsigned(),
            from: group.you,
            member: ask.member,
            state: word(ask.state).unwrap_or_default(),
            why: ask.why.and_then(|why| match why {
                PersonAskEnd::You => Some("author".to_owned()),
                why => word(why),
            }),
            again: ask.again,
        });
        wire::TopicGroup {
            you: group.you,
            members: members.collect(),
            people: people.collect(),
            asks: asks.collect(),
            sandbox: None,
            read_by: Vec::new(),
            away: self.is_missing(&group.id),
            rests: None,
            out_of_use: None,
        }
    }

    /// Every group shown as the devices see it, to tell what a change around them changed.
    pub(super) fn groups_now(&self) -> HashMap<String, wire::TopicGroup> {
        let topics = self.group_topics().filter(|_| self.groups_shown());
        let now = topics.filter_map(|(meta, _)| Some((meta.id.clone(), self.group_now(meta)?)));
        now.collect()
    }

    /// What a group's members do for it.
    pub(super) fn group_state(record: &GroupRecord) -> TopicState {
        let group = match &record.group {
            Group::Chat(group) => group,
            // What waits for the owner is no question of this person's.
            Group::Person(group) => {
                let rests = |member: PersonMemberIs| member == PersonMemberIs::Rests;
                return match group.members.iter().all(|member| rests(member.state)) {
                    true => TopicState::Idle,
                    false => TopicState::Running,
                };
            }
        };
        let here = || group.members.iter().filter(|member| !member.left);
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
            Listed::All { .. } => true,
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
            Listed::All { groups, partial } => (Some(groups), !partial),
            Listed::Off | Listed::Away => (None, false),
        };
        let lacks = |groups: &Vec<Group>| {
            let there: HashSet<&str> = groups.iter().map(Group::id).collect();
            let lacks = self.group_topics();
            let lacks = lacks.filter(|(_, record)| !there.contains(record.group.id()));
            lacks
                .map(|(meta, record)| (meta.id.clone(), record.group.id().to_owned()))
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
        self.put_group(Group::Chat(group), Some(0))
    }

    /// The owner deleted the group, or this person left it: its chat goes at once.
    pub(crate) fn group_over(&mut self, topic: &str) -> Result<()> {
        self.groups.changes += 1;
        self.drop_group(topic)
    }

    fn put_group(&mut self, group: Group, counted: Option<u64>) -> Result<String> {
        // The owner's mute is the group's, a person's their app's.
        let muted = match &group {
            Group::Chat(group) => Some(group.muted),
            Group::Person(_) => None,
        };
        if let Some(topic) = self.group_topic(group.id()) {
            if let Some(muted) = muted {
                self.mute_group(&topic, muted)?;
            }
            let meta = self.persisted.topics.get_mut(&topic).expect("found above");
            let record = meta.group_chat.as_mut().expect("found by it");
            if record.group != group {
                group.title().clone_into(&mut meta.name);
                record.group = group;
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
            name: group.title().to_owned(),
            group: None,
            created_ms: group.created_ms(),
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
            muted: muted == Some(true),
            snoozed_until_ms: None,
            settled: None,
            pr_settled: None,
            woke_at_ms: None,
            last_active_ms: None,
            group_chat: Some(GroupRecord { group, counted }),
        };
        self.persisted.topics.insert(id.clone(), topic.clone());
        if topic.muted {
            self.muted.insert(id.clone());
        }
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

    /// Counts what is said to the reader among a group's new `rows`, in their order, that no device has
    /// read, and tells a person's devices of the last that names or answers them.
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
        for row in rows.iter().filter(|row| row.counts) {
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
        let to_you = rows.iter().rev().filter(|row| row.n > read_n && !muted);
        if let Some((row, (name, answers))) = to_you
            .filter_map(|row| Some((row, row.to_you.as_ref()?)))
            .next()
        {
            let how = if *answers { "replied" } else { "wrote" };
            // As the devices name the row.
            let id = format!("{}.{}", log.chat, row.n);
            notify_group(self, topic, id, format!("{name} {how} to you."));
        }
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

    /// What a list says of a group's newest message: who wrote it, but of the reader's own.
    pub(super) fn group_said(&self, topic: &str, kept: &KeptChat, said: &str) -> Option<String> {
        let group = &self.group_chat_of(topic)?.group;
        let by = kept.by.filter(|by| *by != group.you())?;
        Some(format!("{}: {said}", group.name_of(by)?))
    }
}

/// A word of the worker's as the devices get it.
fn word(word: impl Serialize) -> Option<String> {
    let word = serde_json::to_value(word).ok()?;
    word.as_str().map(str::to_owned)
}
