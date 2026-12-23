//! What the owner and people do in a group.

use crate::event::{Inviting, Joining, Now, Refused, Size};
use crate::keeper::{Keeper, id};
use crate::model::*;
use crate::names::{same, unique};
use crate::shown::Shown;
use vendetta_protocol::group_prompt::MAX_ASKED;

const MINUTE_MS: i64 = 60_000;

impl Keeper {
    #[allow(clippy::too_many_arguments, reason = "the event's own fields")]
    pub(crate) fn send(
        &mut self,
        now: &mut Now,
        by: No,
        send: String,
        mut to: Vec<No>,
        re: Option<String>,
        size: Size,
        files: Vec<File>,
    ) -> Result<String, Refused> {
        if !self.group.is_reader(by) {
            return Err(Refused::NotHere);
        }
        let known = |entry: &&Entry| entry.from == by && entry.send.as_deref() == Some(&send);
        if let Some(entry) = self.group.entries.iter().rev().find(known) {
            // Sent again, as after a crash: its text is here once more.
            let id = entry.id.clone();
            self.live.unread.remove(&id);
            self.live.texts.insert(id.clone());
            return Ok(id);
        }
        let mut seen = vec![by];
        to.retain(|no| {
            let first = !seen.contains(no);
            seen.push(*no);
            first
        });
        if to.is_empty() {
            return Err(Refused::Nobody);
        }
        let here = |no: &No| self.group.is_agent(*no) || self.group.is_reader(*no);
        if !to.iter().all(here) {
            return Err(Refused::NotHere);
        }
        if let Some(re) = &re {
            self.seen(by, re)?;
        }
        if size.characters == 0 && files.is_empty() {
            return Err(Refused::Empty);
        }
        let agents: Vec<No> = to
            .iter()
            .copied()
            .filter(|no| self.group.is_agent(*no))
            .collect();
        let note = agents.is_empty();
        if note && size.characters > NOTE_CHARACTERS {
            return Err(Refused::TooLong(size.characters - NOTE_CHARACTERS));
        }
        if !note && size.quoted > MAX_ASKED {
            return Err(Refused::TooLong(size.over));
        }
        self.allow(now.ms, by, note)?;
        if by == OWNER && !note {
            self.new_round();
        }
        let kind = if note { Kind::Note } else { Kind::Message };
        let tell = to
            .iter()
            .filter(|no| self.group.is_reader(**no))
            .map(|to| Tell {
                to: *to,
                why: Told::Named,
            })
            .collect();
        let asks: Vec<Ask> = agents.iter().map(|no| self.ask(by, *no)).collect();
        let entry = Entry {
            id: id(now),
            at_ms: self.group.at(now.ms),
            from: by,
            kind,
            to,
            send: Some(send),
            re,
            size: size.quoted,
            files,
            asks,
            tell,
        };
        let id = entry.id.clone();
        self.live.texts.insert(id.clone());
        self.group.entries.push(entry);
        self.tell_held(&id);
        Ok(id)
    }

    /// The entry `id`, as `by` may see it.
    fn seen(&self, by: No, id: &str) -> Result<&Entry, Refused> {
        self.group
            .entry(id)
            .filter(|entry| self.group.sees(by, entry))
            .ok_or(Refused::NoEntry)
    }

    /// The entry `id`, for `by` to resend or cancel: a person their own alone.
    fn own(&self, by: No, id: &str) -> Result<&Entry, Refused> {
        let entry = self.seen(by, id)?;
        if by == OWNER || entry.from == by {
            Ok(entry)
        } else {
            Err(Refused::NoEntry)
        }
    }

    /// Whether a person may send one more now, and counts it.
    fn allow(&mut self, now_ms: i64, by: No, note: bool) -> Result<(), Refused> {
        if by == OWNER {
            return Ok(());
        }
        let waits = |entry: &&Entry| entry.from == by && entry.asks.iter().any(Ask::waits);
        let waiting = self.group.entries.iter().filter(waits).count();
        let Some(person) = self.group.person_mut(by) else {
            return Err(Refused::NotHere);
        };
        // A clock that was set back or on counts from then on.
        person
            .sent_ms
            .retain(|sent| now_ms.abs_diff(*sent) < MINUTE_MS.unsigned_abs());
        if person.sent_ms.len() >= PERSON_MINUTE {
            return Err(Refused::TooFast);
        }
        if !note && waiting >= PERSON_WAITING {
            return Err(Refused::TooMany);
        }
        person.sent_ms.push(now_ms);
        Ok(())
    }

    /// The owner wrote to agents: every count starts again, what agents held
    /// is dropped, and what people held goes on as far as their new count.
    fn new_round(&mut self) {
        self.group.agent_asks = 0;
        for person in &mut self.group.people {
            person.asks = 0;
        }
        for entry in &mut self.group.entries {
            let person = self
                .group
                .people
                .iter_mut()
                .find(|person| person.no == entry.from);
            let Some(person) = person else {
                drop_asks(&mut entry.asks, Dropped::Newer, |ask| {
                    matches!(ask.state, AskState::Held(_))
                });
                continue;
            };
            for ask in &mut entry.asks {
                if matches!(ask.state, AskState::Held(_)) && person.asks < PERSON_ASKS {
                    person.asks += 1;
                    ask.state = AskState::Waiting;
                }
            }
        }
    }

    /// A new ask of `member` by the owner or a person, held past their count.
    fn ask(&mut self, by: No, member: No) -> Ask {
        let held = match self.group.person_mut(by) {
            Some(person) if person.asks >= PERSON_ASKS => true,
            Some(person) => {
                person.asks += 1;
                false
            }
            None => false,
        };
        Ask {
            member,
            state: if held {
                AskState::Held(Held::Person)
            } else {
                AskState::Waiting
            },
            released_ms: None,
            cut: false,
        }
    }

    /// Alerts the owner to `entry` when an ask of it is held.
    pub(crate) fn tell_held(&mut self, entry: &str) {
        let tell = Tell {
            to: OWNER,
            why: Told::Held,
        };
        if let Some(entry) = self.group.entry_mut(entry)
            && entry
                .asks
                .iter()
                .any(|ask| matches!(ask.state, AskState::Held(_)))
            && !entry.tell.contains(&tell)
        {
            entry.tell.push(tell);
        }
    }

    pub(crate) fn resend(
        &mut self,
        at: i64,
        by: No,
        id: &str,
        member: Option<No>,
    ) -> Result<(), Refused> {
        let entry = self.own(by, id)?;
        let shown: Vec<_> = self
            .asks(entry)
            .into_iter()
            .filter(|ask| ask.counts && member.is_none_or(|no| no == ask.member))
            .collect();
        let again: Vec<No> = shown
            .iter()
            .filter(|ask| ask.shown != Shown::NotDelivered)
            .map(|ask| ask.member)
            .collect();
        if again.is_empty() {
            return Err(if shown.is_empty() {
                Refused::Nothing
            } else {
                Refused::NoText
            });
        }
        for no in again {
            let mut ask = self.ask(by, no);
            if by == OWNER {
                ask.released_ms = Some(at);
            }
            if let Some(entry) = self.group.entry_mut(id) {
                entry.asks.push(ask);
            }
        }
        self.tell_held(id);
        Ok(())
    }

    pub(crate) fn cancel(&mut self, by: No, id: &str, member: Option<No>) -> Result<(), Refused> {
        self.own(by, id)?;
        let entry = self.group.entry_mut(id).ok_or(Refused::NoEntry)?;
        let dropped = drop_asks(&mut entry.asks, Dropped::Cancelled, |ask| {
            member.is_none_or(|no| no == ask.member)
        });
        if dropped {
            Ok(())
        } else {
            Err(Refused::Nothing)
        }
    }

    pub(crate) fn release(&mut self, at: i64, id: &str) -> Result<(), Refused> {
        let entry = self.group.entry_mut(id).ok_or(Refused::NoEntry)?;
        let mut released = false;
        for ask in &mut entry.asks {
            if matches!(ask.state, AskState::Held(_)) {
                ask.state = AskState::Waiting;
                ask.released_ms = Some(at);
                released = true;
            }
        }
        if released {
            Ok(())
        } else {
            Err(Refused::Nothing)
        }
    }

    /// Ends what runs, and with all of it drops what waits. What was begun
    /// before asks nobody from now on, whenever it speaks.
    pub(crate) fn stop(
        &mut self,
        now: &mut Now,
        by: No,
        member: Option<No>,
    ) -> Result<(), Refused> {
        if !self.group.is_reader(by) {
            return Err(Refused::NotHere);
        }
        let mut stopped: Vec<No> = self
            .group
            .agents()
            .map(|agent| agent.no)
            .filter(|no| member.is_none_or(|member| member == *no))
            .collect();
        if member.is_some() && stopped.is_empty() {
            return Err(Refused::NotHere);
        }
        let all = stopped.clone();
        stopped.retain(|no| {
            let runs = self.group.turns.iter().any(|turn| {
                turn.member == *no
                    && (turn.open() || turn.state == TurnState::NotConfirmed)
                    && !self.group.stopped(turn)
            });
            let waits = member.is_none()
                && self
                    .group
                    .entries
                    .iter()
                    .any(|entry| entry.ask(*no).is_some_and(Ask::waits));
            runs || waits
        });
        if member.is_none() {
            for entry in &mut self.group.entries {
                drop_asks(&mut entry.asks, Dropped::Stopped, |_| true);
            }
        }
        let at = if stopped.is_empty() {
            self.group.at(now.ms)
        } else {
            self.happens(now, by, Kind::Stopped, stopped)
        };
        for member in self
            .group
            .members
            .iter_mut()
            .filter(|one| all.contains(&one.no))
        {
            // Nothing begun since the last one: nothing more to say of it.
            let turn = self
                .group
                .turns
                .iter()
                .rev()
                .find(|turn| turn.member == member.no);
            if turn.is_some_and(|turn| turn.at_ms >= member.stopped_ms) {
                member.stopped_ms = at;
            }
        }
        Ok(())
    }

    /// Whether an agent may join, as its worker answered: the one place where
    /// that is decided, for pickers too.
    pub fn admits(
        &self,
        address: &Address,
        state: &vendetta_protocol::rpc::groups::MemberState,
    ) -> Result<(), Refused> {
        use vendetta_protocol::rpc::groups::Why;
        if !state.ok {
            return Err(Refused::Cannot(state.reason.unwrap_or(Why::Gone)));
        }
        if state.place.as_ref() != Some(&self.group.place) {
            return Err(Refused::Cannot(Why::Place));
        }
        let same = |member: &Member| {
            member.address == *address
                || (member.address.worker == address.worker
                    && member.conversation == state.conversation)
        };
        if self.group.agents().any(same) {
            return Err(Refused::Already);
        }
        if self.group.agents().count() >= MAX_MEMBERS {
            return Err(Refused::Full);
        }
        Ok(())
    }

    pub(crate) fn join(&mut self, joining: Joining) -> Result<(), Refused> {
        let Joining {
            no,
            address,
            name,
            state,
        } = joining;
        self.admits(&address, &state)?;
        // A number given for it, and to no one yet.
        let given = (1..=self.group.last_no).contains(&no);
        if !given || self.group.member(no).is_some() || self.group.person(no).is_some() {
            return Err(Refused::Already);
        }
        let name = if name.trim().is_empty() {
            &state.name
        } else {
            &name
        };
        let name = unique(name, &self.group.taken(no));
        self.group.members.push(Member {
            no,
            address,
            harness: state.provider,
            name,
            was: Vec::new(),
            conversation: state.conversation,
            cursor: state.cursor,
            read_ms: 0,
            stopped_ms: 0,
            left: false,
        });
        self.live
            .members
            .insert(no, crate::keeper::Standing::default());
        Ok(())
    }

    pub(crate) fn invite(&mut self, inviting: Inviting, at: i64) -> Result<No, Refused> {
        if self
            .group
            .readers()
            .any(|person| person.address == inviting.address)
        {
            return Err(Refused::Already);
        }
        if self.group.readers().count() >= MAX_PEOPLE {
            return Err(Refused::Full);
        }
        self.group.last_no += 1;
        let no = self.group.last_no;
        self.group.people.push(Person {
            no,
            address: inviting.address,
            name: String::new(),
            from_ms: if inviting.before { 0 } else { at },
            asks: 0,
            sent_ms: Vec::new(),
            left: false,
        });
        self.name_person(no, &inviting.name);
        Ok(no)
    }

    /// Names a person: only another person's, or the owner's, makes it take a
    /// number; an agent called the same takes one itself.
    fn name_person(&mut self, no: No, name: &str) {
        let taken: Vec<&str> = self
            .group
            .readers()
            .filter(|person| person.no != no)
            .map(|person| person.name.as_str())
            .chain([self.group.owner.as_str()])
            .collect();
        let name = unique(name, &taken);
        if let Some(person) = self.group.person_mut(no) {
            person.name = name;
        }
    }

    /// Gives each agent called as a person or the owner a number.
    pub(crate) fn number_agents(&mut self, now: &mut Now) {
        let called: Vec<(No, String)> = self
            .group
            .agents()
            .filter(|member| {
                self.group
                    .readers()
                    .map(|person| &person.name)
                    .chain([&self.group.owner])
                    .any(|name| same(name, &member.name))
            })
            .map(|member| (member.no, member.name.clone()))
            .collect();
        for (no, name) in called {
            self.name_agent(now, no, &name);
        }
    }

    /// Gives an agent a name, and says so. The old one counts for the turns
    /// begun under it.
    fn name_agent(&mut self, now: &mut Now, no: No, name: &str) {
        let name = unique(name, &self.group.taken(no));
        let Some(member) = self.group.member(no) else {
            return;
        };
        if member.name == name {
            return;
        }
        let was = member.name.clone();
        let kind = Kind::Renamed {
            was: was.clone(),
            name: name.clone(),
        };
        let until_ms = self.happens(now, OWNER, kind, vec![no]);
        if let Some(member) = self.group.member_mut(no) {
            member.name = name;
            member.was.push(Was {
                name: was,
                until_ms,
            });
        }
    }

    pub(crate) fn rename(&mut self, now: &mut Now, no: No, name: &str) -> Result<(), Refused> {
        if self.group.is_agent(no) {
            self.name_agent(now, no, name);
            return Ok(());
        }
        if !self.group.is_reader(no) {
            return Err(Refused::NotHere);
        }
        if no == OWNER {
            self.group.owner = vendetta_protocol::group_prompt::plain_name(name);
        } else {
            self.name_person(no, name);
        }
        self.number_agents(now);
        Ok(())
    }

    pub(crate) fn remove(&mut self, now: &mut Now, by: No, no: No) -> Result<(), Refused> {
        let here = self.group.is_agent(no) || (no != OWNER && self.group.is_reader(no));
        if !here || !(by == OWNER || by == no) {
            return Err(Refused::NotHere);
        }
        let kind = Kind::Left {
            why: None,
            to: None,
        };
        let why = if by == no {
            Dropped::Left
        } else {
            Dropped::Removed
        };
        self.leaves(now, by, no, kind, why);
        Ok(())
    }

    /// Takes someone out of the group: what they asked and were asked and
    /// waits is dropped, and a member's turn is its own from now on.
    pub(crate) fn leaves(&mut self, now: &mut Now, by: No, no: No, kind: Kind, why: Dropped) {
        for entry in &mut self.group.entries {
            let theirs = entry.from == no;
            drop_asks(&mut entry.asks, why, |ask| theirs || ask.member == no);
            entry.tell.retain(|tell| tell.to != no);
        }
        if let Some(member) = self.group.member_mut(no) {
            member.left = true;
            self.live.members.remove(&no);
            self.live.left.push(no);
            let sending = |turn: &&Turn| turn.member == no && turn.state == TurnState::Sending;
            if let Some(turn) = self.group.turns.iter().find(sending) {
                let id = turn.id.clone();
                self.unsent(&id, AskState::Dropped(why));
            }
            for turn in &mut self.group.turns {
                if turn.member == no && !matches!(turn.state, TurnState::Over(_)) {
                    turn.state = TurnState::Over(Some(Ended::Left));
                }
            }
        }
        if let Some(person) = self.group.person_mut(no) {
            person.left = true;
            person.sent_ms.clear();
        }
        self.happens(now, by, kind, vec![no]);
    }
}

/// Drops those of `asks` that wait or are held and `which` picks; whether any
/// was.
fn drop_asks(asks: &mut [Ask], why: Dropped, which: impl Fn(&Ask) -> bool) -> bool {
    let mut any = false;
    for ask in asks.iter_mut().filter(|ask| ask.waits() && which(ask)) {
        ask.state = AskState::Dropped(why);
        any = true;
    }
    any
}
