//! What a person of the host asks of the groups they are in (docs/protocol.md, "People in group
//! chats"). Who asks was made out by the worker with their link. Each call looks anew whether they
//! are in the group, and what goes out is put together here, field by field, from the engine and
//! the log: never from what the owner is told.

use crate::{
    Error, Groups, Home, Message, Slot, State,
    owner::checked,
    step::{KINDS, lock},
    view,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashSet;
use vendetta_groups::{Data, Group, Keeper, OWNER, PersonIs, Source, TurnIs, Was};
use vendetta_message_log::{File, Kind, Row};
use vendetta_protocol::rpc::{
    group_chats::{AskEnd, AskIs, TurnWait},
    group_people::*,
};

type Result<T> = std::result::Result<T, Error>;

/// The most bytes of text in one page, besides its last row.
const TEXT: usize = 1024 * 1024;

impl<H: Home> Groups<H> {
    pub fn person_groups(&self, who: &PersonIs) -> Result<PersonGroupList> {
        let state = self.state();
        if !state.read {
            return Err(Error::Failed);
        }
        let usable = |slot: &&Slot| slot.keeper.is_some() && slot.out_of_use.is_none();
        let used = state.groups.values().filter(usable);
        let groups = used.filter_map(|slot| {
            let keeper = slot.keeper.as_ref()?;
            let you = keeper.group().person_who(who)?;
            Some(group(keeper, you))
        });
        Ok(PersonGroupList {
            groups: groups.collect(),
            partial: state.groups.values().any(|slot| match &slot.keeper {
                Some(keeper) => {
                    slot.out_of_use.is_some() && keeper.group().person_who(who).is_some()
                }
                None => true,
            }),
        })
    }

    pub fn person_read(&self, who: &PersonIs, asked: &PersonGroupRead) -> Result<PersonRows> {
        self.act(|it, state| {
            let (group, chat, you) = it.within(state, who, &asked.group)?;
            let limit = asked.limit.unwrap_or(MAX_ROWS).clamp(1, MAX_ROWS);
            let end = group.taken + 1;
            let hidden = you.from_n;
            let (after, before) = match (asked.after, asked.before) {
                (_, Some(before)) if before <= hidden + 1 => return Err(Error::NoMessage),
                (Some(after), before) => {
                    let after = after.clamp(hidden, group.taken);
                    let most = after.saturating_add(limit as i64 + 1);
                    (after, before.unwrap_or(end).min(end).min(most))
                }
                (None, before) => {
                    let before = before.unwrap_or(end).min(end);
                    (hidden.max(before - 1 - limit as i64), before)
                }
            };
            let log = it.home.log().ok_or(Error::Failed)?;
            let mut rows = lock(&log).between(chat, &KINDS, (after, before), limit)?;
            let (mut first, mut last) = (after + 1, (before - 1).max(after));
            let mut left = TEXT;
            let mut fits = |row: &Row| {
                let fits = left > 0;
                left = left.saturating_sub(row.text.len());
                fits
            };
            if asked.after.is_some() {
                let kept = rows.iter().take_while(|row| fits(row)).count();
                if let Some(row) = rows.get(kept) {
                    last = row.n.unwrap_or(last + 1) - 1;
                }
                rows.truncate(kept);
            } else {
                let kept = rows.iter().rev().take_while(|row| fits(row)).count();
                let cut = rows.len() - kept;
                if let Some(row) = cut.checked_sub(1).and_then(|at| rows.get(at)) {
                    first = row.n.unwrap_or(first - 1) + 1;
                }
                rows.drain(..cut);
            }
            Ok(PersonRows {
                more: match asked.after {
                    Some(_) => last < group.taken,
                    None => first > hidden + 1,
                },
                rows: rows
                    .iter()
                    .filter_map(|row| shown(group, you, row))
                    .collect(),
                first,
                last,
            })
        })
    }

    pub fn person_file(&self, who: &PersonIs, asked: &PersonGroupFile) -> Result<PersonPiece> {
        let (log, file) = self.act(|it, state| {
            let (group, chat, you) = it.within(state, who, &asked.group)?;
            if asked.n <= you.from_n || asked.n > group.taken {
                return Err(Error::NoMessage);
            }
            let log = it.home.log().ok_or(Error::Failed)?;
            let around = (asked.n - 1, asked.n + 1);
            let row = lock(&log).between(chat, &KINDS, around, 1)?.pop();
            let files = row.filter(|row| shown(group, you, row).is_some());
            let mut files = files.into_iter().flat_map(|row| row.files);
            let file = files.nth(asked.file).filter(is_picture);
            Ok((log, file.ok_or(Error::NoMessage)?))
        })?;
        // Read without the lock of the groups: it may be large.
        let bytes = lock(&log).file(&file.hash)?.ok_or(Error::NoMessage)?;
        let from = usize::try_from(asked.offset).unwrap_or(usize::MAX);
        let from = from.min(bytes.len());
        let to = (from + MAX_PIECE).min(bytes.len());
        Ok(PersonPiece {
            media_type: file.media_type,
            size: bytes.len() as u64,
            data: STANDARD.encode(&bytes[from..to]),
        })
    }

    /// Writes a message of theirs down and gives its number.
    pub fn person_send(&self, who: &PersonIs, id: &str, message: Message) -> Result<i64> {
        self.act(|it, state| {
            let from = it.within(state, who, id)?.2.no;
            let send = checked(from, &message)?;
            it.send_in(state, id, &send, message.files)
        })
    }

    pub fn person_asks_again(&self, who: &PersonIs, id: &str, row: i64, no: u32) -> Result<()> {
        self.as_person(who, id, |keeper, step, by| {
            keeper.ask_again(step, by, row, no)
        })
    }

    /// Stop, or with `row` what that message of theirs asks `no` is taken back.
    pub fn person_stop(&self, who: &PersonIs, asked: &PersonGroupStop) -> Result<()> {
        if asked.row.is_some() && asked.no.is_none() {
            return Err(Error::Invalid("whom that message asks is needed too"));
        }
        self.as_person(who, &asked.group, |keeper, step, by| {
            match (asked.row, asked.no) {
                (Some(row), Some(no)) => keeper.cancel(step, by, row, no),
                (_, no) => keeper.stop(step, by, no),
            }
        })
    }

    /// Takes them out, if they are in it: asked again it is done all the same.
    pub fn person_leaves(&self, who: &PersonIs, id: &str) -> Result<()> {
        let left = self.as_person(who, id, |keeper, step, by| keeper.remove(step, by, None));
        match left {
            Err(Error::None) => Ok(()),
            left => left,
        }
    }

    /// The worker `line` has these people, as of `as_of_ms`: any other of it, made before that, is
    /// in no group any more. False when one may still be in a group: it is to be told again.
    pub fn people_are(&self, line: &str, people: &[WorkersPerson], as_of_ms: i64) -> bool {
        let known: HashSet<(&str, i64)> = (people.iter())
            .map(|person| (person.name.as_str(), person.created_ms))
            .collect();
        let mut state = self.state();
        if !state.read {
            return false;
        }
        let all_out = self.take_out_people(&mut state, |person| {
            person.worker == line
                // A second is as fine as the time is that a person was made.
                && person.created_ms + 1000 <= as_of_ms
                && !known.contains(&(person.name.as_str(), person.created_ms))
        });
        self.done(state);
        all_out
    }

    /// Takes the people out whom `which` names; false when that failed for one.
    pub(crate) fn take_out_people(
        &self,
        state: &mut State,
        which: impl Fn(&PersonIs) -> bool,
    ) -> bool {
        let mut out = Vec::new();
        for (id, slot) in &state.groups {
            let group = slot.keeper.as_ref().map(Keeper::group);
            let people = group.into_iter().flat_map(Group::people);
            let people = people.filter(|person| which(&person.is));
            out.extend(people.map(|person| (id.clone(), person.no)));
        }
        let mut all_out = true;
        for (id, no) in out {
            let went = self.step(state, &id, Vec::new(), |keeper, step| {
                keeper.remove(step, no, None)
            });
            all_out &= went.is_some_and(|went| went.is_ok());
        }
        all_out
    }

    fn as_person(
        &self,
        who: &PersonIs,
        id: &str,
        act: impl FnOnce(
            &mut Keeper,
            &mut crate::Step,
            u32,
        ) -> std::result::Result<(), vendetta_groups::Refused>,
    ) -> Result<()> {
        self.act(|it, state| {
            let by = it.within(state, who, id)?.2.no;
            it.on(state, id, |keeper, step| act(keeper, step, by))
        })
    }

    /// A group in use that they are in, with its chat and who they are there. Of any other they are
    /// told only that they are in no such group.
    fn within<'a>(
        &self,
        state: &'a mut State,
        who: &PersonIs,
        id: &str,
    ) -> Result<(&'a Group, &'a str, &'a vendetta_groups::Person)> {
        if !state.read {
            return Err(Error::Failed);
        }
        let used = self.is_in_use(state, id);
        let slot = state.groups.get(id).ok_or(Error::None)?;
        // One whose file can't be read may be theirs.
        let keeper = slot.keeper.as_ref().ok_or(Error::Failed)?;
        let you = keeper.group().person_who(who).ok_or(Error::None)?;
        match &slot.chat {
            Some(chat) if used => Ok((keeper.group(), chat, you)),
            _ => Err(Error::Failed),
        }
    }
}

fn group(keeper: &Keeper, you: &vendetta_groups::Person) -> PersonGroup {
    let group = keeper.group();
    let members = group.agents().map(|member| {
        let turn = group.open_turn(member.no);
        let waits_for = turn.and_then(|turn| keeper.waits_for(&turn.id));
        PersonMember {
            no: member.no,
            name: member.name.clone(),
            state: match (waits_for, turn) {
                (Some((TurnWait::Question | TurnWait::Approval, _)), _) => {
                    PersonMemberIs::WaitsForOwner
                }
                (_, Some(turn)) if turn.is == TurnIs::Given => PersonMemberIs::Works,
                _ if group.waits_on(member.no) => PersonMemberIs::Waits,
                _ => PersonMemberIs::Rests,
            },
        }
    });
    let people = group.people().map(|person| PersonNamed {
        no: person.no,
        name: person.name.clone(),
    });
    let asks = view::asks(group).filter(|ask| ask.from == you.no);
    PersonGroup {
        id: group.id.clone(),
        title: group.title.clone(),
        you: you.no,
        members: members.collect(),
        people: people.collect(),
        asks: (asks.map(|ask| PersonAsk {
            row: ask.row,
            member: ask.member,
            state: ask_is(ask.state),
            why: ask.why.map(ask_end),
            again: ask.again && ask.state != AskIs::Held,
        }))
        .collect(),
        first: you.from_n + 1,
        last: group.taken,
    }
}

fn ask_is(state: AskIs) -> PersonAskIs {
    match state {
        AskIs::Waiting => PersonAskIs::Waiting,
        AskIs::Held => PersonAskIs::Held,
        AskIs::Given => PersonAskIs::Given,
        AskIs::Answered => PersonAskIs::Answered,
        AskIs::OwnChat => PersonAskIs::OwnChat,
        AskIs::Unanswered => PersonAskIs::Unanswered,
        AskIs::Cancelled => PersonAskIs::Cancelled,
        AskIs::MayHaveArrived => PersonAskIs::MayHaveArrived,
    }
}

fn ask_end(why: AskEnd) -> PersonAskEnd {
    match why {
        AskEnd::Owner => PersonAskEnd::Owner,
        AskEnd::Author => PersonAskEnd::You,
        AskEnd::Stopped | AskEnd::Interrupted => PersonAskEnd::Stopped,
        AskEnd::Left | AskEnd::Deleted => PersonAskEnd::Left,
        AskEnd::Outdated
        | AskEnd::Lost
        | AskEnd::Error
        | AskEnd::Exited
        | AskEnd::Cleared
        | AskEnd::NotStarted
        | AskEnd::Moved => PersonAskEnd::Failed,
    }
}

/// A row as they are told it: none of what is for the owner alone, or can't be read.
fn shown(group: &Group, you: &vendetta_groups::Person, row: &Row) -> Option<PersonRow> {
    let n = row.n.filter(|n| *n > you.from_n)?;
    let data: Data = serde_json::from_str(row.data.as_deref()?).ok()?;
    let who = data.who.as_ref();
    let (kind, from) = match (row.kind, data.what) {
        (Kind::Message, None) => (PersonRowKind::Message, data.from?),
        (Kind::Reply, None) => (PersonRowKind::Reply, data.from?),
        (Kind::Notice, Some(Was::Joined)) => (PersonRowKind::Joined, who?.no),
        (Kind::Notice, Some(Was::Left)) => (PersonRowKind::Left, who?.no),
        (Kind::Notice, Some(Was::OwnChat)) => (PersonRowKind::OwnChat, who?.no),
        _ => return None,
    };
    let is_said = matches!(kind, PersonRowKind::Message | PersonRowKind::Reply);
    let files = row.files.iter().map(|file| PersonFile {
        media_type: file.media_type.clone(),
        size: u64::try_from(file.size).unwrap_or(0),
        picture: is_picture(file),
    });
    let name = match from {
        OWNER => "",
        from => group.name_of(from).unwrap_or_default(),
    };
    let sent = row.source.as_ref().filter(|_| from == you.no);
    let sent = sent.and_then(|source| Source::sent_as(&source.id, from));
    Some(PersonRow {
        client_id: sent.map(str::to_owned),
        n,
        at_ms: row.at_ms,
        kind,
        from,
        name: name.to_owned(),
        text: if is_said {
            row.text.clone()
        } else {
            String::new()
        },
        cut: data.cut,
        to_you: data.to.contains(&you.no),
        re: data.re.filter(|re| *re > you.from_n),
        re_earlier: data.re.is_some_and(|re| re <= you.from_n),
        files: files.collect(),
        linked: match kind {
            PersonRowKind::Reply => data.files,
            _ => 0,
        },
    })
}

fn is_picture(file: &File) -> bool {
    file.media_type.starts_with("image/")
}
