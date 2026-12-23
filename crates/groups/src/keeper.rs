//! One group in the hands of its keeper: a step at a time.

use crate::act::drop_asks;
use crate::event::{Call, Done, Effect, Event, Inviting, Joining, Now, Position, Refused, State};
use crate::model::*;
use crate::shown::Changed;
use std::collections::{BTreeMap, HashMap, HashSet};
use vendetta_protocol::group_prompt::plain_name;
use vendetta_protocol::rpc::groups::{Place, Resume, Why};

/// A group and what is known now.
#[derive(Clone, Debug)]
pub struct Keeper {
    pub(crate) group: Group,
    pub(crate) live: Live,
}

/// What a restart forgets, and learns again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Live {
    /// The entries whose texts are elsewhere than the group says
    /// ([`Keeper::text`]): with the caller, or not to be read now.
    pub texts: HashMap<String, Text>,
    pub members: BTreeMap<No, Standing>,
    /// Calls that have no answer yet.
    pub out: HashSet<Call>,
    /// Turns whose workers know of their stop.
    pub stopped: HashSet<String>,
    /// Alerts that are being given.
    pub telling: HashSet<(String, No, Told)>,
    /// Members that left in this step.
    pub left: Vec<No>,
}

impl Live {
    /// The owner or a person asks member `no`: it may be started for that.
    pub fn asked(&mut self, no: No) {
        if let Some(standing) = self.members.get_mut(&no) {
            standing.failed = None;
        }
    }
}

/// Where the text of an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Text {
    /// With the caller, in memory.
    Here,
    /// In a transcript: a reply, or a message in a prompt that asked it.
    There,
    /// There, on a host that is away.
    NotNow,
    /// Only whoever sent it may still have it.
    Nowhere,
}

/// A member, as far as is known.
#[derive(Clone, Debug)]
pub(crate) struct Standing {
    /// None until it is told: then nothing is asked of it.
    pub state: Option<State>,
    /// It was told since the last start was given.
    pub heard: bool,
    /// It could not be started again when it was told to stand so: not once
    /// more before it is told otherwise, or someone asks.
    pub failed: Option<Why>,
    /// Its transcript has more than was read.
    pub more: bool,
}

impl Default for Standing {
    fn default() -> Self {
        Self {
            state: None,
            heard: false,
            failed: None,
            more: true,
        }
    }
}

/// A group to make.
#[derive(Clone, Debug)]
pub struct New {
    /// Random, and the group's for good.
    pub id: String,
    pub place: Place,
    pub title: String,
    pub owner: String,
    pub members: Vec<Joining>,
    pub people: Vec<Inviting>,
}

/// A step taken, not yet so: the keeper is as it was until [`Step::commit`].
///
/// One that cannot be saved is not committed, and never was. What was wished
/// is refused; what a member's worker or a link said is given again as an
/// event, or, where it answers a call, [`Event::NoAnswer`] for that call:
/// that alone needs no save, and the call is made again.
#[must_use = "a step that is not committed never was"]
pub struct Step<'a> {
    keeper: &'a mut Keeper,
    next: Keeper,
    effects: Vec<Effect>,
    /// The group to write, whole and synced, before the step is committed;
    /// none when a restart would miss nothing of it.
    pub save: Option<Vec<u8>>,
    /// What of the group shows anew.
    pub changed: Changed,
    pub done: Done,
}

impl Step<'_> {
    /// Makes it so, and gives what to do.
    pub fn commit(self) -> Vec<Effect> {
        *self.keeper = self.next;
        self.effects
    }
}

impl Keeper {
    /// A new group. Saved ([`Keeper::save`]) before anything else is done.
    pub fn new(new: New, now: &Now) -> Result<Self, Refused> {
        let mut keeper = Self::with(Group {
            id: new.id,
            place: new.place,
            title: plain_name(&new.title),
            created_ms: now.ms,
            owner: plain_name(&new.owner),
            last_no: 0,
            agent_asks: 0,
            members: Vec::new(),
            people: Vec::new(),
            entries: Vec::new(),
            turns: Vec::new(),
            transcripts: Vec::new(),
        });
        // The agents' numbers come first; their names give way to people's.
        keeper.group.last_no = No::try_from(new.members.len()).map_err(|_| Refused::Full)?;
        for inviting in new.people {
            keeper.invite(inviting, 0)?;
        }
        for joining in new.members {
            keeper.join(joining)?;
        }
        Ok(keeper)
    }

    pub(crate) fn with(group: Group) -> Self {
        let members = group
            .agents()
            .map(|member| (member.no, Standing::default()));
        let live = Live {
            members: members.collect(),
            ..Live::default()
        };
        Self { group, live }
    }

    pub fn group(&self) -> &Group {
        &self.group
    }

    /// Takes one thing that happened.
    pub fn step(&mut self, now: &mut Now, event: Event) -> Result<Step<'_>, Refused> {
        let mut next = self.clone();
        let done = next.happened(now, event)?;
        let mut effects = next.start(now);
        next.tidy();
        next.due(&mut effects);
        Ok(Step {
            save: if next.group.lasts(&self.group) {
                Some(next.save()?)
            } else {
                None
            },
            changed: Changed::between(self, &next),
            keeper: self,
            next,
            effects,
            done,
        })
    }

    /// Ends the group: every membership, whatever its members still do. The
    /// caller removes what it saved.
    pub fn delete(self) -> Vec<Effect> {
        let leave = |member: &Member| Effect::Leave { no: member.no };
        self.group.agents().map(leave).collect()
    }

    fn tidy(&mut self) {
        let entries = self.group.entries.len();
        self.group.tidy();
        if self.group.entries.len() < entries {
            let kept: HashSet<&str> = self
                .group
                .entries
                .iter()
                .map(|one| one.id.as_str())
                .collect();
            self.live.texts.retain(|id, _| kept.contains(id.as_str()));
        }
    }

    fn happened(&mut self, now: &mut Now, event: Event) -> Result<Done, Refused> {
        let at = self.group.at(now.ms);
        match event {
            Event::Send {
                by,
                send,
                to,
                re,
                size,
                files,
            } => {
                return self
                    .send(now, by, send, to, re, size, files)
                    .map(Done::Entry);
            }
            Event::Resend { by, entry, member } => self.resend(at, by, &entry, member)?,
            Event::Cancel { by, entry, member } => self.cancel(by, &entry, member)?,
            Event::Release { entry } => self.release(at, &entry)?,
            Event::Stop { by, member } => self.stop(now, by, member)?,
            Event::Number => {
                self.group.last_no += 1;
                return Ok(Done::Number(self.group.last_no));
            }
            Event::Join(joining) => {
                let no = joining.no;
                self.join(*joining)?;
                self.happens(now, OWNER, Kind::Joined, vec![no]);
            }
            Event::Invite(inviting) => {
                let no = self.invite(inviting, at)?;
                self.happens(now, OWNER, Kind::Joined, vec![no]);
                self.give_way(now, no);
            }
            Event::Remove { by, no } => self.remove(now, by, no)?,
            Event::Rename { no, name } => {
                if !self.group.is_agent(no) && !self.group.is_reader(no) {
                    return Err(Refused::NotHere);
                }
                self.rename(now, no, &name);
            }
            Event::Title(title) => self.group.title = plain_name(&title),
            Event::Linked => self.live.texts.retain(|_, text| *text == Text::Here),
            Event::State { no, state } => self.stands(no, state),
            Event::More { no } => {
                if let Some(standing) = self.live.members.get_mut(&no) {
                    standing.more = true;
                }
            }
            Event::Gone { no, why, to } => self.gone(now, no, why, to),
            Event::Started { turn, answer } => self.started(now, &turn, &answer),
            Event::Unwritten { turn, entries } => self.unwritten(&turn, &entries),
            Event::Stopped { turn, over } => self.was_stopped(&turn, over),
            Event::Read(read) => self.read(now, *read),
            Event::NoAnswer(call) => self.no_answer(&call),
            Event::Told { entry, to, why } => {
                if let Some(entry) = self.group.entry_mut(&entry) {
                    entry.tell.retain(|tell| (tell.to, tell.why) != (to, why));
                }
                self.live.telling.remove(&(entry, to, why));
            }
        }
        Ok(Done::Yes)
    }

    /// Puts one line that says what happened into the timeline.
    pub(crate) fn happens(&mut self, now: &mut Now, from: No, kind: Kind, to: Vec<No>) -> i64 {
        let at_ms = self.group.at(now.ms);
        self.group.entries.push(Entry {
            id: id(now),
            at_ms,
            from,
            kind,
            to,
            send: None,
            re: None,
            size: 0,
            files: Vec::new(),
            asks: Vec::new(),
            tell: Vec::new(),
        });
        at_ms
    }

    /// Where an entry's text is, as far as is known.
    pub(crate) fn text(&self, entry: &Entry) -> Text {
        let asked = || self.group.prompts(entry).next().is_some();
        match self.live.texts.get(&entry.id) {
            Some(text) => *text,
            None if entry.kind != Kind::Message || asked() => Text::There,
            None => Text::Nowhere,
        }
    }

    /// The messages whose texts and files are still to be kept: an agent is to
    /// take them, or took them and its prompt was not seen yet.
    pub fn keeps(&self) -> impl Iterator<Item = &Entry> {
        self.group.entries.iter().filter(|entry| {
            let unseen = |turn: &str| {
                let turn = self.group.turn(turn);
                turn.is_some_and(|turn| {
                    turn.prompt.is_none() && !matches!(turn.state, TurnState::Over(_))
                })
            };
            let mut asks = entry.asks.iter();
            entry.kind == Kind::Message
                && asks.any(|ask| ask.waits() || ask.turn().is_some_and(unseen))
        })
    }

    /// The entries that wait for member `no` and can be read: the owner's
    /// first, then the oldest.
    pub(crate) fn waiting(&self, no: No) -> Vec<&Entry> {
        let mut waiting: Vec<&Entry> = self
            .group
            .entries
            .iter()
            .filter(|entry| {
                entry
                    .ask(no)
                    .is_some_and(|ask| ask.state == AskState::Waiting)
                    && matches!(self.text(entry), Text::Here | Text::There)
            })
            .collect();
        waiting.sort_by_key(|entry| entry.from != OWNER);
        waiting
    }

    /// Drops messages whose text is nowhere and whose author has left: nobody
    /// is there to send them again.
    fn drop_gone(&mut self) {
        let gone: Vec<String> = self
            .group
            .entries
            .iter()
            .filter(|entry| {
                entry.asks.iter().any(Ask::waits)
                    && self.text(entry) == Text::Nowhere
                    && self.group.left(entry.from).is_some()
            })
            .map(|entry| entry.id.clone())
            .collect();
        for id in gone {
            if let Some(entry) = self.group.entry_mut(&id) {
                drop_asks(&mut entry.asks, Dropped::Gone, |_| true);
            }
        }
    }

    /// Starts a turn for each member that would take one.
    fn start(&mut self, now: &mut Now) -> Vec<Effect> {
        self.drop_gone();
        let agents: Vec<No> = self.group.agents().map(|member| member.no).collect();
        let mut effects = Vec::new();
        for no in agents {
            self.hold_exited(no);
            if let Some(start) = self.start_one(now, no) {
                effects.push(Effect::Start(Box::new(start)));
            }
        }
        effects
    }

    fn start_one(&mut self, now: &mut Now, no: No) -> Option<crate::Start> {
        let standing = self.live.members.get(&no)?;
        if standing.failed.is_some() {
            return None;
        }
        let needs = match standing.state? {
            State::Rest => None,
            State::Not {
                why: Why::Exited, ..
            } => Some(Resume::Person),
            State::Not {
                why: Why::Paused, ..
            } => Some(Resume::Owner),
            State::Not { .. } | State::Away => return None,
        };
        let mut waiting = self.waiting(no);
        let starts = |entry: &&Entry| {
            entry
                .ask(no)
                .is_some_and(|ask| self.group.word(entry, ask) >= needs)
        };
        if !waiting.iter().any(starts) || self.group.open_turn(no).is_some() {
            return None;
        }
        let (member, turn) = (self.group.member(no)?, id(now));
        let mut start = self.group.plan(member, &waiting, turn.clone());
        if start.resume < needs {
            // What came before leaves no room for what may start it.
            waiting.retain(starts);
            start = self.group.plan(member, &waiting, turn);
        }
        let at_ms = self.group.at(now.ms);
        let asked = start.carried.iter().filter(|carried| carried.asked);
        for (nth, carried) in asked.enumerate() {
            let entry = self.group.entry_mut(&carried.entry)?;
            let cut = Group::cuts(entry);
            let ask = entry.asks.iter_mut().rev().find(|ask| ask.member == no)?;
            ask.cut = cut;
            ask.state = AskState::InTurn {
                turn: start.turn.clone(),
                nth,
            };
        }
        self.group.turns.push(Turn {
            id: start.turn.clone(),
            member: no,
            at_ms,
            state: TurnState::Sending,
            replied: false,
            prompt: None,
        });
        self.live.out.insert(Call::Turn(start.turn.clone()));
        self.live.members.entry(no).or_default().heard = false;
        Some(start)
    }

    /// Everything else that is to be done and is not being done.
    fn due(&mut self, effects: &mut Vec<Effect>) {
        let live = &mut self.live;
        for member in self.group.agents() {
            let no = member.no;
            let standing = live.members.entry(no).or_default();
            if matches!(standing.state, None | Some(State::Away)) {
                continue;
            }
            for turn in self.group.turns.iter().filter(|turn| turn.member == no) {
                let sending = turn.state == TurnState::Sending;
                if sending && live.out.insert(Call::Turn(turn.id.clone())) {
                    let turn = turn.id.clone();
                    effects.push(Effect::Ask { no, turn });
                }
                let ends = turn.at_ms < member.stopped_ms
                    && (turn.open() || turn.state == TurnState::NotConfirmed);
                if ends
                    && !live.stopped.contains(&turn.id)
                    && live.out.insert(Call::Stop(turn.id.clone()))
                {
                    let turn = turn.id.clone();
                    effects.push(Effect::Stop { no, turn });
                }
            }
            if standing.more && live.out.insert(Call::Read(no)) {
                standing.more = false;
                let from = Position {
                    conversation: member.conversation.clone(),
                    cursor: member.cursor.clone(),
                };
                effects.push(Effect::Read { no, from });
            }
        }
        effects.extend(live.left.drain(..).map(|no| Effect::Leave { no }));
        for entry in &self.group.entries {
            for tell in &entry.tell {
                let key = (entry.id.clone(), tell.to, tell.why);
                if live.telling.insert(key) {
                    effects.push(Effect::Tell {
                        entry: entry.id.clone(),
                        to: tell.to,
                        why: tell.why,
                    });
                }
            }
        }
    }
}

/// A new id: 16 lowercase hex digits, as a turn's are.
pub(crate) fn id(now: &mut Now) -> String {
    format!("{:016x}", (now.ids)())
}

impl Group {
    /// Whether it differs from `before` in more than up to where members are
    /// read: what had nothing in it for the group is read again as well.
    fn lasts(&self, before: &Self) -> bool {
        let Self {
            id,
            place,
            title,
            created_ms,
            owner,
            last_no,
            agent_asks,
            members,
            people,
            entries,
            turns,
            transcripts,
        } = before;
        let at_start = |members: &[Member]| -> Vec<Member> {
            let members = members.iter().cloned();
            members
                .map(|member| Member {
                    cursor: None,
                    ..member
                })
                .collect()
        };
        at_start(&self.members) != at_start(members)
            || (&self.id, &self.place, &self.title, &self.owner) != (id, place, title, owner)
            || (self.created_ms, self.last_no, self.agent_asks)
                != (*created_ms, *last_no, *agent_asks)
            || (&self.people, &self.entries) != (people, entries)
            || (&self.turns, &self.transcripts) != (turns, transcripts)
    }

    /// The time something that happens at `ms` gets: always after the last.
    pub(crate) fn at(&self, ms: i64) -> i64 {
        let entry = self.entries.last().map_or(0, |entry| entry.at_ms);
        let turn = self.turns.last().map_or(0, |turn| turn.at_ms);
        ms.max(entry + 1).max(turn + 1)
    }

    /// Whether an ask of `entry` is not settled yet.
    fn is_open(&self, entry: &Entry) -> bool {
        entry.asks.iter().any(|ask| {
            ask.waits()
                || ask
                    .turn()
                    .and_then(|turn| self.turn(turn))
                    .is_some_and(Turn::open)
        })
    }

    /// Lets go of what a group does not keep.
    fn tidy(&mut self) {
        let old = self.entries.len().saturating_sub(MAX_ENTRIES);
        let mut notes: BTreeMap<No, usize> = BTreeMap::new();
        let mut kept: Vec<bool> = Vec::with_capacity(self.entries.len());
        for (at, entry) in self.entries.iter().enumerate().rev() {
            let newest = if entry.kind == Kind::Note {
                let notes = notes.entry(entry.from).or_default();
                *notes += 1;
                *notes <= MAX_NOTES
            } else {
                true
            };
            kept.push((at >= old && newest) || self.is_open(entry));
        }
        if kept.contains(&false) {
            self.entries.retain(|_| kept.pop() == Some(true));
        }
        let entries = &self.entries;
        let asked: HashSet<&str> = entries
            .iter()
            .flat_map(|entry| entry.asks.iter().filter_map(Ask::turn))
            .collect();
        self.turns.retain(|turn| asked.contains(turn.id.as_str()));
        let used: HashSet<u32> = self.records().map(|record| record.transcript).collect();
        self.transcripts.retain(|one| used.contains(&one.no));
        // Who left is remembered while something here is theirs.
        let named = |no: No| {
            entries
                .iter()
                .any(|entry| entry.from == no || entry.to.contains(&no))
        };
        self.members
            .retain(|member| !member.left || named(member.no));
        self.people
            .retain(|person| !person.left || named(person.no));
    }
}
