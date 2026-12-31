//! A group chat as the apps show it: its members and what each is at, how each ask of a message
//! stands and what can be done about it, whom a message would ask, and which agents can join. The
//! server says how things are (`Topic::group_chat`); the words are here.
use crate::fold::fold;
use crate::models::{Message, Topic};
use crate::words::limit_resets;
use serde::Serialize;
use vendetta_app_wire::{
    GROUP_MOST, GROUP_MOST_PEOPLE, GROUP_OWNER, GroupAsk, GroupInvite, GroupMember, Harness,
    TopicGroup,
};

/// What the sheet that adds an agent says of it.
pub const ADDING: &str = "Each agent keeps its own chat and answers from all it knows.";
/// What the composer says, before it is sent, of a message that asks nobody.
pub const ASKS_NOBODY: &str = "This asks nobody. Name an agent with @, or reply to one.";
/// What a key for an agent's queue says in a group.
pub const NO_QUEUE: &str = "A group has no queue: a message goes at once.";
/// What a key for an agent's terminal, or its jobs, says in a group.
pub const NO_TERMINAL: &str = "Each agent of the group has its own chat and terminal.";
/// Why an agent more can't be added, and why a person more can't.
const FULL: &str = "A group has 8 agents at most";
const FULL_OF_PEOPLE: &str = "A group has 32 people at most";
/// What the picker of people says where there is nobody.
pub const NO_PEOPLE: &str = "Nobody else uses this Vendetta yet.";
/// The two ways to add a person: what they read.
pub const FROM_NOW: &str = "From now on";
pub const ALL: &str = "All that was said";
/// What a message's `@` reads as the owner, beside the members' names.
const OWNER_NAMES: [&str; 2] = ["owner", "the owner"];

/// The title of the sheet that shows and changes who is in a group, and of its menu row.
pub const AGENTS: &str = "Agents and people";
/// Under a message too long for the group, for the owner and for a person.
const CUT: &str = "The rest is in its writer's own chat.";
const CUT_THERE: &str = "It was longer. The rest stays with the owner.";
/// Over a reply to a message from before this person came.
pub const EARLIER: &str = "An earlier message";
/// What asks before a group is deleted.
pub const DELETING: &str = "Its messages go for good. The agents and their own chats stay.";
/// What asks before a person leaves a group.
pub const LEAVING: &str = "What you wrote stays there. Only the owner can add you again.";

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
    /// What it is at for the group, or that its chat isn't here; empty while that is nothing.
    pub words: String,
    /// Stop for it alone.
    pub stops: bool,
}

/// A person's row: the owner is there for the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct PersonRow {
    pub no: u32,
    pub name: String,
    /// What stands under the name; empty while that is nothing.
    pub words: String,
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
    pub people: Vec<PersonRow>,
    /// Who reads it here may add, rename and remove: the owner alone, while it can be reached.
    pub changes: bool,
    /// They may leave it, which the owner does not.
    pub leaves: bool,
    pub asks: Vec<AskLine>,
    /// What it is at, in one line over the composer; none while nothing waits or runs.
    pub says: Option<String>,
    /// Stop for all: something waits or runs.
    pub stops: bool,
    /// Why nothing but reading works now.
    pub note: Option<String>,
    /// Who else reads what it asks its agents, in their own chats; none while nobody does.
    pub read_by: Option<String>,
    /// Nothing can be written in it, not even to wait.
    pub closed: bool,
    /// Why no agent can be added; none where one can.
    pub full: Option<String>,
    /// The same of a person.
    pub full_of_people: Option<String>,
}

/// A person the picker lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct Invites {
    /// As `group_add_person` names them.
    pub person: String,
    pub name: String,
    /// Why they can't be added, which their greyed row says.
    pub why: Option<String>,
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

/// The group's name of who wrote or was asked, as the reader is told it.
pub fn name_of(group: &TopicGroup, no: u32) -> &str {
    if no == group.you {
        return "You";
    }
    if no == GROUP_OWNER {
        return "The owner";
    }
    let members = group.members.iter().map(|one| (one.no, &one.name));
    let people = group.people.iter().map(|one| (one.no, &one.name));
    let mut all = members.chain(people);
    all.find(|(of, _)| *of == no)
        .map_or("Agent", |(_, name)| name)
}

/// Who wrote `message`; none for the reader's own and for a message of no group. A person of the
/// group is told by name on a card of their own ([`crate::row_look::RowKind::Origin`]).
pub fn writer(group: &TopicGroup, message: &Message) -> Option<Writer> {
    let said = message.in_group.as_ref()?;
    let no = said.by;
    let member = group.members.iter().find(|member| member.no == no);
    let is_known = member.is_some() || group.people.iter().any(|person| person.no == no);
    (no != group.you).then(|| Writer {
        name: match &said.name {
            // "From the owner".
            _ if no == GROUP_OWNER => "the owner".to_owned(),
            Some(then) if !is_known => then.clone(),
            _ => name_of(group, no).to_owned(),
        },
        topic: member.and_then(|member| member.topic.clone()),
    })
}

/// What stands under a message of the group beside its words: what of it is not to be had here.
pub fn marks(group: &TopicGroup, message: &Message) -> Vec<String> {
    let Some(said) = &message.in_group else {
        return Vec::new();
    };
    let is_owner = group.you == GROUP_OWNER;
    let cut = if is_owner { CUT } else { CUT_THERE };
    let withheld = match said.withheld.as_slice() {
        [] => None,
        [file] => Some(format!(
            "A file ({}) only the owner can open.",
            crate::words::file_size(file.size)
        )),
        files => Some(format!("{} files only the owner can open.", files.len())),
    };
    let linked = match said.linked {
        0 => None,
        1 => Some("A linked file stays with the owner.".to_owned()),
        count => Some(format!("{count} linked files stay with the owner.")),
    };
    let marks = [said.cut.then(|| cut.to_owned()), withheld, linked];
    marks.into_iter().flatten().collect()
}

/// What the sheet that adds a person says before it is done; `all` when they get to read all that
/// was said so far.
pub fn adding_person(group: &TopicGroup, name: &str, all: bool) -> String {
    let reads = match all {
        true => format!("{name} can read all that was said here"),
        false => format!("{name} can read what is said here from now on"),
    };
    let asks = "and ask these agents, which answer from all they know. Approvals stay yours.";
    match group.sandbox {
        Some(_) => format!("{reads} {asks}"),
        None => format!("{reads} {asks} These agents work with your files."),
    }
}

/// The people for the picker, those that can be added first, each part by name.
pub fn invites(group: &TopicGroup, people: &[GroupInvite]) -> Vec<Invites> {
    let is_in = |invite: &GroupInvite| {
        let mut there = group.people.iter().filter(|person| !person.left);
        there.any(|person| person.person.as_deref() == Some(&invite.person))
    };
    let is_full = is_full_of_people(group);
    let mut rows: Vec<Invites> = (people.iter())
        .map(|invite| Invites {
            person: invite.person.clone(),
            name: invite.name.clone(),
            why: if is_in(invite) {
                Some("In the group already".to_owned())
            } else {
                is_full.then(|| FULL_OF_PEOPLE.to_owned())
            },
        })
        .collect();
    rows.sort_by_cached_key(|row| (row.why.is_some(), fold(&row.name), row.person.clone()));
    rows
}

fn is_full_of_people(group: &TopicGroup) -> bool {
    let there = group.people.iter().filter(|person| !person.left);
    there.count() >= GROUP_MOST_PEOPLE as usize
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
        // For a person, who is told no more.
        "turn" => "waits its turn".into(),
        "owner" => "waits for the owner".into(),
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
fn ended(group: &TopicGroup, ask: &GroupAsk, name: &str) -> String {
    let took_back = |who: &str| format!("{who} took back what {name} was asked");
    match ask.why.as_deref() {
        Some("owner") => took_back(name_of(group, GROUP_OWNER)),
        Some("author") => took_back(name_of(group, ask.from)),
        // Who did is in the row that tells of it.
        Some("stopped") => format!("{name} was stopped"),
        Some("failed") => format!("{name} couldn't answer"),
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
        "held" if group.you != GROUP_OWNER => {
            format!("{name} answers once the owner lets it")
        }
        "held" if ask.from == GROUP_OWNER => format!("{name} waits for you"),
        "held" => format!("{} asks {name}", name_of(group, ask.from)),
        "own_chat" => format!("{name} answered in its own chat"),
        "may_have_arrived" => format!("{name} may not have got this"),
        "unanswered" | "cancelled" => ended(group, ask, name),
        _ => return None,
    };
    let works = !group.away && group.out_of_use.is_none();
    let action = match ask.state.as_str() {
        "held" if group.you == GROUP_OWNER => Some(AskAction::LetAnswer),
        "held" => None,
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

fn row(
    group: &TopicGroup,
    member: &GroupMember,
    is_here: impl Fn(&str) -> bool,
    now_ms: i64,
) -> MemberRow {
    let words = match held_up(member, now_ms) {
        Some(words) => alone(&words),
        None if member.busy => "Answering".into(),
        // Another's agents have no chat here to say anything of.
        None if group.you != GROUP_OWNER || member.topic.as_deref().is_some_and(is_here) => {
            String::new()
        }
        // Which chat it is, only its keeper knows.
        None if group.away => "Can't be reached now".into(),
        None => "Its chat is gone".into(),
    };
    MemberRow {
        no: member.no,
        name: member.name.clone(),
        topic: member.topic.clone(),
        harness: member.harness.clone(),
        words,
        stops: !group.away && group.out_of_use.is_none() && member.busy,
    }
}

/// All its agents work in one shared project then, so it is true of each.
fn read_by(group: &TopicGroup) -> Option<String> {
    let names: Vec<&str> = group.read_by.iter().map(String::as_str).collect();
    let names = crate::names::listed(&names)?;
    Some(format!(
        "{names} can read these agents' own chats, and what is asked of them here."
    ))
}

/// The group as its chat shows it now; `is_here`: whether the app has that chat of a member's.
pub fn view(group: &TopicGroup, is_here: impl Fn(&str) -> bool, now_ms: i64) -> GroupView {
    let works = !group.away && group.out_of_use.is_none();
    let is_in = |member: &&GroupMember| !member.left;
    let members: Vec<MemberRow> = (group.members.iter().filter(is_in))
        .map(|member| row(group, member, &is_here, now_ms))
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
    let is_owner = group.you == GROUP_OWNER;
    let person = |no: u32, name: &str| PersonRow {
        no,
        name: name.to_owned(),
        words: if no == group.you {
            "You".to_owned()
        } else {
            String::new()
        },
    };
    let owner = (!is_owner).then(|| person(GROUP_OWNER, name_of(group, GROUP_OWNER)));
    let there = group.people.iter().filter(|one| !one.left);
    let people = owner
        .into_iter()
        .chain(there.map(|one| person(one.no, &one.name)));
    let away = || {
        let why = || crate::chat::held::AWAY_GROUP.to_owned();
        group.away.then(|| group.rests.clone().unwrap_or_else(why))
    };
    GroupView {
        says: says(group, &asks),
        asks,
        stops: works && (group.asks.iter().any(open) || members.iter().any(|row| row.stops)),
        note: group.out_of_use.clone().or_else(away),
        read_by: read_by(group),
        closed: group.out_of_use.is_some(),
        people: people.collect(),
        changes: works && is_owner,
        leaves: works && !is_owner,
        full_of_people: is_full_of_people(group).then(|| FULL_OF_PEOPLE.into()),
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

/// Whether `text` names an agent of the group. A person's name and that of one that left is read
/// too, after those of now, and asks nobody: "@Backend API" is not Backend.
fn names_member(group: &TopicGroup, text: &str) -> bool {
    let (now, left): (Vec<_>, Vec<_>) = group.members.iter().partition(|member| !member.left);
    let (here, gone): (Vec<_>, Vec<_>) = group.people.iter().partition(|person| !person.left);
    let names: Vec<(&str, u32)> = (now.into_iter().map(|one| (one.name.as_str(), one.no)))
        .chain(here.into_iter().map(|one| (one.name.as_str(), one.no)))
        .chain(left.into_iter().map(|one| (one.name.as_str(), one.no)))
        .chain(gone.into_iter().map(|one| (one.name.as_str(), one.no)))
        .chain(OWNER_NAMES.map(|name| (name, GROUP_OWNER)))
        .collect();
    let named = vendetta_group_names::find(text, &names);
    named.into_iter().any(|no| is_in(group, no))
}

/// Which of `titles`, chats or tasks that `@` could name, the group's `@` leaves out, by their
/// places: written after an `@`, each would ask an agent of the group. For a person it is all of
/// them, whose chats are none of the group's business.
pub fn read_as_members(group: &TopicGroup, titles: &[String]) -> Vec<u32> {
    (0..)
        .zip(titles)
        .filter(|(_, title)| group.you != GROUP_OWNER || names_member(group, &format!("@{title} ")))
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
