//! A group chat as the apps show it: its members and what each is at, how each ask of a message
//! stands and what can be done about it, whom a message would ask, and which agents can join. The
//! server says how things are (`Topic::group_chat`); the words are here.
use crate::fold::fold;
use crate::models::{Message, Topic};
use crate::words::limit_resets;
use serde::Serialize;
use vendetta_app_wire::{GROUP_MOST, GROUP_OWNER, GroupAsk, GroupMember, Harness, TopicGroup};

/// What the sheet that adds an agent says of it.
pub const ADDING: &str = "Each agent keeps its own chat and answers from all it knows.";
/// What the composer says, before it is sent, of a message that asks nobody.
pub const ASKS_NOBODY: &str = "This asks nobody. Name an agent with @, or reply to one.";
/// What a key for an agent's queue says in a group.
pub const NO_QUEUE: &str = "A group has no queue: a message goes at once.";
/// What a key for an agent's terminal, or its jobs, says in a group.
pub const NO_TERMINAL: &str = "Each agent of the group has its own chat and terminal.";
/// Why an agent more can't be added.
const FULL: &str = "A group has 8 agents at most";
/// What a message's `@` reads as the owner, beside the members' names.
const OWNER_NAMES: [&str; 2] = ["owner", "the owner"];

/// The title of the sheet that shows and changes who is in a group, and of its menu row.
pub const AGENTS: &str = "Agents";
/// Under a message too long for the group.
pub const CUT: &str = "The rest is in its writer's own chat.";
/// What asks before a group is deleted.
pub const DELETING: &str = "Its messages go for good. The agents and their own chats stay.";

/// Who wrote a message of a group, as it stands over the first of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Writer {
    pub name: String,
    /// Its own chat, which has its picture; none once that is gone.
    pub topic: Option<String>,
}

/// A member's row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemberRow {
    pub no: u32,
    pub name: String,
    /// Its own chat, which has its picture and which a tap opens.
    pub topic: Option<String>,
    pub harness: String,
    /// What it is at for the group; empty while that is nothing.
    pub words: String,
    /// Stop for it alone.
    pub stops: bool,
}

/// What one press does about an ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum AskAction {
    /// `group_ask_again`, titled "Let it answer".
    LetAnswer,
    /// `group_ask_again`, titled "Resend".
    Resend,
}

impl AskAction {
    pub fn title(self) -> &'static str {
        match self {
            AskAction::LetAnswer => "Let it answer",
            AskAction::Resend => "Resend",
        }
    }
}

/// The line under a message for one agent it asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AskLine {
    /// The message, by its `in_group.n`, and the member, as the actions name them.
    pub row: u64,
    pub member: u32,
    /// The agent's name, which a screen reader says after what a press is called.
    pub name: String,
    pub words: String,
    pub action: Option<AskAction>,
    /// What that press is called.
    pub title: Option<String>,
    /// Cancel: it waits, and can be taken back alone.
    pub cancels: bool,
    /// The member's own chat while its turn for this message asks the owner something: that
    /// chat's card shows under the line, and is answered there.
    pub card: Option<String>,
}

/// A group as its chat shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    /// Those in it.
    pub members: Vec<MemberRow>,
    pub asks: Vec<AskLine>,
    /// What it is at, in one line over the composer; none while nothing waits or runs.
    pub says: Option<String>,
    /// Stop for all: something waits or runs.
    pub stops: bool,
    /// Why nothing but reading works now.
    pub note: Option<String>,
    /// Nothing can be written in it, not even to wait.
    pub closed: bool,
    /// Why no agent can be added; none where one can.
    pub full: Option<String>,
}

/// An agent the picker lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct Joins {
    pub topic: String,
    /// Why it can't join, which its greyed row says.
    pub why: Option<String>,
}

/// The group's name of who wrote or was asked.
pub fn name_of(group: &TopicGroup, no: u32) -> &str {
    if no == GROUP_OWNER {
        return "You";
    }
    let member = group.members.iter().find(|member| member.no == no);
    member.map_or("Agent", |member| member.name.as_str())
}

/// Who wrote `message`; none for the owner's and for a message of no group.
pub fn writer(group: &TopicGroup, message: &Message) -> Option<Writer> {
    let no = message.in_group.as_ref()?.by;
    let member = group.members.iter().find(|member| member.no == no);
    (no != GROUP_OWNER).then(|| Writer {
        name: name_of(group, no).to_owned(),
        topic: member.and_then(|member| member.topic.clone()),
    })
}

/// What a new group is called until the owner names it: its agents' names.
pub fn title_of(names: &[&str]) -> String {
    names.join(", ")
}

fn is_waiting(ask: &GroupAsk) -> bool {
    matches!(ask.state.as_str(), "waiting" | "held")
}

/// What keeps a member from what it is asked, as it reads after its name; none where nothing does.
fn held_up(member: &GroupMember, now_ms: i64) -> Option<String> {
    Some(match member.waits_for.as_deref()? {
        "working" => "is busy with something else".into(),
        "question" => "has a question for you".into(),
        "approval" => "needs your approval".into(),
        "limit" => match limit_resets(member.resets_ms, now_ms) {
            resets if resets.is_empty() => "is at its usage limit".into(),
            resets => format!("is at its usage limit. {resets}"),
        },
        "exited" => "is starting".into(),
        "no_input" => "takes no messages now".into(),
        _ => return None,
    })
}

/// The same under its name in its own row: "At its usage limit".
fn alone(words: &str) -> String {
    let words = words.strip_prefix("is ").unwrap_or(words);
    let mut letters = words.chars();
    let first = letters.next().map(|letter| letter.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

/// What a member asks the owner, as the group's row says it: "Bo has a question for you".
pub(crate) fn asking(group: &TopicGroup) -> Option<String> {
    let mut asks = (group.members.iter()).filter(|member| !member.left && asks_owner(member));
    let first = asks.next()?;
    let words = format!("{} {}", first.name, held_up(first, 0)?);
    Some(match asks.count() {
        0 => words,
        more => format!("{words} · {more} more"),
    })
}

fn asks_owner(member: &GroupMember) -> bool {
    matches!(member.waits_for.as_deref(), Some("question" | "approval"))
}

/// What a group with open `asks` is at: what waits for the owner first, then who answers, then
/// what only waits.
fn says(group: &TopicGroup, asks: &[AskLine]) -> Option<String> {
    let rank = |line: &&AskLine| {
        let is_it = |ask: &&GroupAsk| ask.row == line.row && ask.member == line.member;
        let ask = group.asks.iter().find(is_it)?;
        match ask.state.as_str() {
            "given" if line.card.is_some() => Some(0),
            "held" => Some(1),
            "given" => Some(2),
            "waiting" => Some(3),
            _ => None,
        }
    };
    let mut open: Vec<(u8, &AskLine)> = (asks.iter())
        .filter_map(|line| Some((rank(&line)?, line)))
        .collect();
    open.sort_by_key(|(rank, _)| *rank);
    let (_, first) = open.first()?;
    Some(match open.len() - 1 {
        0 => first.words.clone(),
        more => format!("{} · {more} more", first.words),
    })
}

/// Why an ask ended without an answer.
fn ended(name: &str, why: Option<&str>) -> String {
    match why {
        Some("owner") => format!("You took back what {name} was asked"),
        Some("stopped") => format!("You stopped {name}"),
        Some("outdated") => format!("{name} wasn't asked: you wrote again first"),
        Some("left") => format!("{name} left before it answered"),
        Some("lost") => format!("{name} wasn't asked: the message is gone"),
        Some("interrupted") => format!("{name} was interrupted"),
        Some("error") => format!("{name} stopped on an error"),
        Some("exited") => format!("{name} ended before it answered"),
        Some("cleared") => format!("{name} began a new conversation before it answered"),
        Some("not_started") => format!("{name} couldn't be started"),
        Some("moved") => format!("{name} moved to another computer"),
        Some("deleted") => format!("{name}'s chat was deleted"),
        _ => format!("{name} didn't answer"),
    }
}

/// An ask's line; none for one that was answered here, or of a kind this app doesn't know.
fn line(group: &TopicGroup, ask: &GroupAsk, now_ms: i64) -> Option<AskLine> {
    let member = group.members.iter().find(|one| one.no == ask.member)?;
    let name = &member.name;
    let held = held_up(member, now_ms).map(|words| format!("{name} {words}"));
    let words = match ask.state.as_str() {
        "waiting" => held.unwrap_or_else(|| format!("{name} is next")),
        "given" => held
            .filter(|_| member.waits_for.as_deref() != Some("working"))
            .unwrap_or_else(|| format!("{name} is answering")),
        "held" if ask.from == GROUP_OWNER => format!("{name} waits for you"),
        "held" => format!("{} asks {name}", name_of(group, ask.from)),
        "own_chat" => format!("{name} answered in its own chat"),
        "may_have_arrived" => format!("{name} may not have got this"),
        "unanswered" | "cancelled" => ended(name, ask.why.as_deref()),
        _ => return None,
    };
    let works = !group.away && group.out_of_use.is_none();
    let action = match ask.state.as_str() {
        "held" => Some(AskAction::LetAnswer),
        _ if ask.again => Some(AskAction::Resend),
        _ => None,
    }
    .filter(|_| works && !member.left);
    Some(AskLine {
        row: ask.row,
        member: ask.member,
        name: name.clone(),
        words,
        action,
        title: action.map(|action| action.title().to_owned()),
        cancels: works && is_waiting(ask),
        card: member
            .topic
            .clone()
            .filter(|_| ask.state == "given" && asks_owner(member)),
    })
}

fn row(member: &GroupMember, works: bool, now_ms: i64) -> MemberRow {
    let words = match held_up(member, now_ms) {
        Some(words) => alone(&words),
        None if member.busy => "Answering".into(),
        None => String::new(),
    };
    MemberRow {
        no: member.no,
        name: member.name.clone(),
        topic: member.topic.clone(),
        harness: member.harness.clone(),
        words,
        stops: works && member.busy,
    }
}

/// The group as its chat shows it now.
pub fn view(group: &TopicGroup, now_ms: i64) -> GroupView {
    let works = !group.away && group.out_of_use.is_none();
    let is_in = |member: &&GroupMember| !member.left;
    let members: Vec<MemberRow> = (group.members.iter().filter(is_in))
        .map(|member| row(member, works, now_ms))
        .collect();
    let open = |ask: &GroupAsk| is_waiting(ask) || ask.state == "given";
    let mut asks: Vec<AskLine> = (group.asks.iter())
        .filter_map(|ask| line(group, ask, now_ms))
        .collect();
    // One turn may answer several messages: its card stands under the newest.
    let mut carded: Vec<String> = Vec::new();
    for line in asks.iter_mut().rev() {
        if let Some(topic) = &line.card {
            if carded.contains(topic) {
                line.card = None;
            } else {
                carded.push(topic.clone());
            }
        }
    }
    let away = || {
        let why = || crate::chat::held::AWAY_GROUP.to_owned();
        group.away.then(|| group.rests.clone().unwrap_or_else(why))
    };
    GroupView {
        says: says(group, &asks),
        asks,
        stops: works && (group.asks.iter().any(open) || members.iter().any(|row| row.stops)),
        note: group.out_of_use.clone().or_else(away),
        closed: group.out_of_use.is_some(),
        full: (members.len() >= GROUP_MOST as usize).then(|| FULL.into()),
        members,
    }
}

/// Whether what is written now, an answer to `replied` or to nothing, would ask no agent, which the
/// composer says before it goes. The group's keeper reads the names by the same code.
pub fn asks_nobody(group: &TopicGroup, text: &str, replied: Option<&Message>) -> bool {
    let by = replied.and_then(|message| message.in_group.as_ref());
    !by.is_some_and(|message| is_in(group, message.by)) && !names_member(group, text)
}

fn is_in(group: &TopicGroup, no: u32) -> bool {
    (group.members.iter()).any(|member| member.no == no && !member.left)
}

/// Whether `text` names an agent of the group. A name of one that left is read too, after those of
/// now, and asks nobody: "@Backend API" is not Backend.
fn names_member(group: &TopicGroup, text: &str) -> bool {
    let (now, left): (Vec<_>, Vec<_>) = group.members.iter().partition(|member| !member.left);
    let names: Vec<(&str, u32)> = (now.into_iter().chain(left))
        .map(|member| (member.name.as_str(), member.no))
        .chain(OWNER_NAMES.map(|name| (name, GROUP_OWNER)))
        .collect();
    let named = vendetta_group_names::find(text, &names);
    named.into_iter().any(|no| is_in(group, no))
}

/// Which of `titles`, chats or tasks that `@` could name, the group's `@` leaves out, by their
/// places: written after an `@`, each would ask an agent of the group.
pub fn read_as_members(group: &TopicGroup, titles: &[String]) -> Vec<u32> {
    (0..)
        .zip(titles)
        .filter(|(_, title)| names_member(group, &format!("@{title} ")))
        .map(|(place, _)| place)
        .collect()
}

/// The sandbox a chat's agent works in; none outside every sandbox.
fn sandbox(topic: &Topic) -> Option<&str> {
    topic.sandbox.as_ref().map(|sandbox| sandbox.name.as_str())
}

/// Why `topic`'s agent can't be in a group of the place `place`, that of its first agent; none
/// before there is one. What only its computer knows it refuses itself, as the agent is added.
fn why_not(
    topic: &Topic,
    harnesses: &[Harness],
    place: Option<Option<&str>>,
) -> Option<&'static str> {
    let keeps = topic.provider.as_deref().is_none_or(|provider| {
        let harness = harnesses.iter().find(|harness| harness.id == provider);
        harness.is_none_or(|harness| harness.capabilities.iter().any(|c| c == "transcripts"))
    });
    if topic.shared.is_some() || !topic.shares.is_empty() {
        Some("Another person shares it")
    } else if topic.start.is_some() {
        Some("It is still starting")
    } else if topic.ended.is_some() {
        Some("Its conversation can't go on")
    } else if !keeps {
        Some("Its messages aren't kept")
    } else {
        match (place?, sandbox(topic)) {
            (place, own) if place == own => None,
            (None, _) => Some("It works in a sandbox, the others don't"),
            (_, None) => Some("The others work in a sandbox"),
            _ => Some("It works in another sandbox"),
        }
    }
}

/// The agents of `topics` for the picker, those that can join first, each part by name. `group` is
/// the one they would join, none for a new one, and `picked` the chats picked so far, the first of
/// which gives a new one its place; one picked already stays free to be taken out again.
pub fn joins<'a>(
    topics: impl Iterator<Item = &'a Topic> + Clone,
    group: Option<&TopicGroup>,
    picked: &[&str],
    harnesses: &[Harness],
) -> Vec<Joins> {
    let first = picked.first().and_then(|id| {
        let topic = topics.clone().find(|topic| topic.id == *id);
        topic.map(sandbox)
    });
    let place = group.map(|group| group.sandbox.as_deref()).or(first);
    let members: Vec<&GroupMember> = group
        .iter()
        .flat_map(|group| group.members.iter().filter(|member| !member.left))
        .collect();
    let is_full = members.len() + picked.len() >= GROUP_MOST as usize;
    let mut rows: Vec<(Joins, String)> = topics
        .filter(|topic| topic.group_chat.is_none())
        .map(|topic| {
            let is_in = |member: &&GroupMember| member.topic.as_deref() == Some(topic.id.as_str());
            let why = if picked.contains(&topic.id.as_str()) {
                None
            } else if members.iter().any(is_in) {
                Some("In the group already")
            } else {
                why_not(topic, harnesses, place).or(is_full.then_some(FULL))
            };
            let joins = Joins {
                topic: topic.id.clone(),
                why: why.map(str::to_owned),
            };
            (joins, fold(&topic.title))
        })
        .collect();
    rows.sort_by(|(a, name), (b, other)| {
        let key = |row: &Joins| row.why.is_some();
        (key(a), name, &a.topic).cmp(&(key(b), other, &b.topic))
    });
    rows.into_iter().map(|(joins, _)| joins).collect()
}
