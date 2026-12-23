//! What a turn's prompt carries: the messages it asks, and what else was said
//! since the member last read.

use crate::model::{Entry, File, Group, Kind, Member, No, OWNER};
use vendetta_protocol::group_prompt::{
    self, From, MAX_ASKED, MAX_NAME, MAX_PROMPT, MAX_READ, Prompt, ReplyTo, cut_to,
};
use vendetta_protocol::rpc::groups::Resume;

/// The most entries a member reads beside what it is asked.
const READS: usize = 20;
/// The most bytes of all of them.
const READ_BYTES: usize = 32 * 1024;
/// The most characters of the time an entry shows.
const TIME: usize = 32;

/// A turn to start, all but its texts.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub turn: String,
    pub no: No,
    /// The member's, by its provider ID.
    pub harness: String,
    /// The conversation it is written for.
    pub conversation: String,
    pub resume: Option<Resume>,
    pub title: String,
    /// The members' names, `you` among them.
    pub members: Vec<String>,
    pub you: usize,
    pub people: Vec<String>,
    /// Messages it has not read that are not here.
    pub left_out: usize,
    /// In the timeline's order.
    pub carried: Vec<Carried>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    pub entry: String,
    pub at_ms: i64,
    pub from: From,
    /// It asks this member: whole, or cut at `most` bytes for an agent's.
    pub asked: bool,
    pub most: usize,
    pub re: Option<Reply>,
    pub files: Vec<File>,
}

/// What a carried entry replies to.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// Another one here, by its place.
    Here(usize),
    /// An entry that is not: its first line is quoted.
    Line(String),
}

/// A prompt, and the files that go with it, by their message's place in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    pub text: String,
    pub files: Vec<(usize, File)>,
}

impl Start {
    /// Writes the prompt. `text` reads an entry's; `time` is how one shows.
    /// A text that cannot be read is left out and counted, but one the member
    /// is asked: then those are the error, and nothing is sent.
    pub fn write(
        &self,
        mut text: impl FnMut(&str) -> Option<String>,
        time: impl Fn(i64) -> String,
    ) -> Result<Written, Vec<String>> {
        let texts: Vec<Option<String>> = self
            .carried
            .iter()
            .map(|carried| text(&carried.entry))
            .collect();
        let read = || self.carried.iter().zip(&texts);
        let missing: Vec<String> = read()
            .filter(|(carried, text)| carried.asked && text.is_none())
            .map(|(carried, _)| carried.entry.clone())
            .collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        // Where each stands once those that cannot be read are out.
        let place = |at: usize| {
            texts[at]
                .as_ref()
                .map(|_| texts[..at].iter().flatten().count())
        };
        let mut files = Vec::new();
        let mut entries = Vec::new();
        for (carried, said) in read() {
            let Some(said) = said else { continue };
            let reply_to = match &carried.re {
                Some(Reply::Here(at)) => place(*at).map(ReplyTo::Entry),
                Some(Reply::Line(entry)) => text(entry).and_then(|text| {
                    let line = text.lines().find(|line| !line.trim().is_empty())?;
                    Some(ReplyTo::Line(line.to_owned()))
                }),
                None => None,
            };
            if carried.asked {
                files.extend(
                    carried
                        .files
                        .iter()
                        .map(|file| (entries.len(), file.clone())),
                );
            }
            let (text, cut) = cut_to(said, carried.most);
            entries.push(group_prompt::Entry {
                from: carried.from.clone(),
                to_you: carried.asked,
                at: time(carried.at_ms).chars().take(TIME).collect(),
                reply_to,
                attached: carried.files.len(),
                cut,
                text,
            });
        }
        let unreadable = texts.iter().filter(|text| text.is_none()).count();
        Ok(Written {
            text: group_prompt::write(&self.prompt(entries, unreadable)),
            files,
        })
    }

    fn prompt(&self, entries: Vec<group_prompt::Entry>, unreadable: usize) -> Prompt {
        Prompt {
            harness: self.harness.clone(),
            turn: self.turn.clone(),
            title: self.title.clone(),
            members: self.members.clone(),
            you: self.you,
            people: self.people.clone(),
            left_out: self.left_out,
            unreadable,
            entries,
            files: Vec::new(),
        }
    }

    /// The most bytes the prompt takes without its entries.
    fn head(&self) -> usize {
        // Each count at its longest, and the line about marks in quoted text,
        // which any entry with one brings.
        let head = Self {
            left_out: MAX_PROMPT,
            ..self.clone()
        };
        let marked = group_prompt::Entry {
            from: From::Owner,
            to_you: false,
            at: String::new(),
            reply_to: None,
            attached: 0,
            cut: false,
            text: "@".into(),
        };
        group_prompt::write(&head.prompt(vec![marked], MAX_PROMPT)).len()
    }

    /// The most bytes an entry's header takes.
    fn header(&self, entry: &Carried) -> usize {
        let with = |entries| group_prompt::write(&self.prompt(entries, 0)).len();
        let shown = group_prompt::Entry {
            from: entry.from.clone(),
            to_you: entry.asked,
            at: "0".repeat(TIME),
            reply_to: entry
                .re
                .as_ref()
                .map(|_| ReplyTo::Line("\u{1f600}".repeat(MAX_NAME))),
            attached: entry.files.len(),
            cut: true,
            text: String::new(),
        };
        // Its number may have more digits.
        with(vec![shown]) - with(Vec::new()) + 4
    }
}

impl Group {
    fn author(&self, no: No) -> From {
        if no == OWNER {
            return From::Owner;
        }
        match self.person(no) {
            Some(person) => From::Person(person.name.clone()),
            None => From::Agent(
                self.member(no)
                    .map_or_else(String::new, |member| member.name.clone()),
            ),
        }
    }

    fn carried(&self, entry: &Entry, asked: bool) -> Carried {
        Carried {
            entry: entry.id.clone(),
            at_ms: entry.at_ms,
            from: self.author(entry.from),
            asked,
            most: if asked { MAX_ASKED } else { MAX_READ },
            re: entry
                .re
                .as_deref()
                .and_then(|re| self.entry(re))
                .filter(|re| re.readable())
                .map(|re| Reply::Line(re.id.clone())),
            files: entry.files.clone(),
        }
    }

    /// Whether member `member`'s conversation has not read `entry`, and may.
    fn unread(&self, member: &Member, cleared_ms: i64, entry: &Entry) -> bool {
        entry.at_ms > member.read_ms
            && entry.readable()
            // Its own it has, but those it wrote before a clear.
            && (entry.from != member.no || entry.at_ms < cleared_ms)
    }

    /// Whether `entry` is, or may have been, asked of `member` in this
    /// conversation: read as an ask, never beside one.
    fn asks(&self, member: &Member, cleared_ms: i64, entry: &Entry) -> bool {
        entry
            .asks
            .iter()
            .filter(|ask| ask.member == member.no)
            .any(|ask| {
                ask.waits()
                    || ask
                        .turn()
                        .and_then(|turn| self.turn(turn))
                        .is_some_and(|turn| turn.at_ms > cleared_ms)
            })
    }

    /// The turn that asks `member` of `waiting`, first to last: all that fit
    /// whole, and before them what it has not read.
    pub(crate) fn plan(&self, member: &Member, waiting: &[&Entry], turn: String) -> Start {
        let agents: Vec<&Member> = self.agents().collect();
        let mut start = Start {
            turn,
            no: member.no,
            harness: member.harness.clone(),
            conversation: member.conversation.clone(),
            resume: None,
            title: self.title.clone(),
            members: agents.iter().map(|agent| agent.name.clone()).collect(),
            you: agents
                .iter()
                .position(|agent| agent.no == member.no)
                .unwrap_or_default(),
            people: self.readers().map(|person| person.name.clone()).collect(),
            left_out: 0,
            carried: Vec::new(),
        };
        let mut room = MAX_PROMPT.saturating_sub(start.head());
        for entry in waiting {
            let carried = self.carried(entry, true);
            let takes = start.header(&carried) + entry.size.min(carried.most);
            if takes > room && !start.carried.is_empty() {
                break;
            }
            room = room.saturating_sub(takes);
            if let Some(ask) = entry.ask(member.no) {
                start.resume = start.resume.max(self.word(entry, ask));
            }
            start.carried.push(carried);
        }
        let cleared_ms = self.cleared_ms(member.no);
        let asked: Vec<String> = start.carried.iter().map(|one| one.entry.clone()).collect();
        let unread: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|entry| self.unread(member, cleared_ms, entry) && !asked.contains(&entry.id))
            .collect();
        let mut bytes = READ_BYTES;
        let mut reads = 0;
        for entry in unread
            .iter()
            .rev()
            .filter(|entry| !self.asks(member, cleared_ms, entry))
            .take(READS)
        {
            let carried = self.carried(entry, false);
            let size = entry.size.min(carried.most);
            let takes = start.header(&carried) + size;
            if size > bytes || takes > room {
                break;
            }
            bytes -= size;
            room -= takes;
            reads += 1;
            start.carried.push(carried);
        }
        start.left_out = unread.len() - reads;
        start.carried.sort_by_key(|carried| carried.at_ms);
        let places: Vec<String> = start.carried.iter().map(|one| one.entry.clone()).collect();
        for carried in &mut start.carried {
            if let Some(Reply::Line(entry)) = &carried.re
                && let Some(at) = places.iter().position(|place| place == entry)
            {
                carried.re = Some(Reply::Here(at));
            }
        }
        start
    }

    /// Whether only the start of `entry` goes to an agent it asks.
    pub(crate) fn cuts(entry: &Entry) -> bool {
        matches!(entry.kind, Kind::Reply(_)) && entry.size > MAX_ASKED
    }
}
