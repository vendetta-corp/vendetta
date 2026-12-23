//! What clients show of a group, as data: the words are theirs
//! (docs/dev/plans/groups.md, "The apps").

use crate::event::State;
use crate::keeper::{Keeper, Text};
use crate::model::*;
use std::collections::HashMap;
use vendetta_protocol::rpc::groups::Why;

/// What became of an entry's ask of one member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Queued, and for what; none while it is on its way, or until its member
    /// is told of after a restart.
    Queued(Option<Waits>),
    Held(Held),
    Read,
    NotConfirmed,
    /// Its text is nowhere: whoever sent it may send it again under its ID.
    NotDelivered,
    /// Its turn ended without an answer, of itself or for a reason.
    NoAnswer(Option<Ended>),
    Not(Dropped),
}

/// What a queued ask waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// The member is not at rest.
    For { why: Why, resets_ms: Option<i64> },
    /// A host or a sandbox is out of reach.
    Away,
}

impl Waits {
    /// Whether something works meanwhile: the member is at work, at a question
    /// of its own, or on its way.
    pub fn busy(self) -> bool {
        matches!(
            self,
            Self::For {
                why: Why::Working
                    | Why::Question
                    | Why::Approval
                    | Why::Resuming
                    | Why::Starting
                    | Why::Conversation
                    | Why::NoInput,
                ..
            }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskShown {
    pub member: No,
    pub shown: Shown,
    /// It has no answer and its author has not written to that agent since:
    /// it is red, counted, and can be sent again.
    pub counts: bool,
    pub released_ms: Option<i64>,
    /// Only the start of the text went to it.
    pub cut: bool,
}

/// What a member does for the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stand {
    pub no: No,
    pub word: Word,
    /// Since when; none for one that is ready or away.
    pub since_ms: Option<i64>,
    /// Who its turn is for.
    pub asked_by: Vec<No>,
    /// Its turn ends once its card is answered.
    pub stops: bool,
}

/// A question or an approval counts only in a turn of the group's, a limit
/// wherever it was reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Approval,
    Question,
    Limit,
    Working,
    Away,
    Ready,
}

/// The group's own row in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub sign: Sign,
    pub section: Section,
    pub approvals: usize,
    pub questions: usize,
    /// Messages of people's with an ask that is held.
    pub held_people: usize,
    /// Replies of agents' with one.
    pub held_agents: usize,
    /// Agents whose newest ask from this reader has no answer.
    pub no_answer: usize,
    pub limited: usize,
    pub working: usize,
    pub members: usize,
    /// Asks that wait, and how many of them for a busy member.
    pub queued: usize,
    pub queued_busy: usize,
    /// What waits for the owner longest.
    pub wait: Option<Wait>,
    /// The start of the longest turn at work.
    pub working_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Approval,
    /// Also a person's held message.
    Question,
    Limit,
    Working,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    NeedsYou,
    Working,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    /// A member's card, with its question or its approval.
    Card { no: No, since_ms: i64 },
    /// A person's held message.
    Held { entry: String, since_ms: i64 },
}

impl Wait {
    pub fn since_ms(&self) -> i64 {
        match self {
            Self::Card { since_ms, .. } | Self::Held { since_ms, .. } => *since_ms,
        }
    }
}

/// What of a group shows anew after a step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// Entries that are new, or whose asks stand otherwise.
    pub entries: Vec<String>,
    /// Who is in it, what it is called, or how its members or its row stand.
    pub group: bool,
}

impl Changed {
    pub(crate) fn between(before: &Keeper, after: &Keeper) -> Self {
        let turns = (before.turns(), after.turns());
        let known: HashMap<&str, &Entry> = before
            .group
            .entries
            .iter()
            .map(|entry| (entry.id.as_str(), entry))
            .collect();
        let same = |entry: &Entry| {
            known
                .get(entry.id.as_str())
                .is_some_and(|was| before.asks_of(was, &turns.0) == after.asks_of(entry, &turns.1))
        };
        let entries = after
            .group
            .entries
            .iter()
            .filter(|entry| !same(entry))
            .map(|entry| entry.id.clone())
            .collect();
        let head = |keeper: &Keeper| {
            let group = &keeper.group;
            let agents: Vec<(No, String)> = group
                .agents()
                .map(|member| (member.no, member.name.clone()))
                .collect();
            let people: Vec<(No, String)> = group
                .readers()
                .map(|person| (person.no, person.name.clone()))
                .collect();
            (group.title.clone(), group.owner.clone(), agents, people)
        };
        Self {
            entries,
            group: head(before) != head(after)
                || before.stands_now() != after.stands_now()
                || before.row(OWNER) != after.row(OWNER),
        }
    }
}

type Turns<'a> = HashMap<&'a str, &'a Turn>;

impl Keeper {
    fn turns(&self) -> Turns<'_> {
        self.group
            .turns
            .iter()
            .map(|turn| (turn.id.as_str(), turn))
            .collect()
    }

    /// What became of an entry, by member, in the order it names them.
    pub fn asks(&self, entry: &Entry) -> Vec<AskShown> {
        self.asks_of(entry, &self.turns())
    }

    fn asks_of(&self, entry: &Entry, turns: &Turns) -> Vec<AskShown> {
        let mut members: Vec<No> = Vec::new();
        for ask in &entry.asks {
            if !members.contains(&ask.member) {
                members.push(ask.member);
            }
        }
        members
            .into_iter()
            .filter_map(|no| {
                let ask = entry.ask(no)?;
                let shown = self.shown(entry, ask, turns);
                Some(AskShown {
                    member: no,
                    shown,
                    counts: self.group.is_agent(no)
                        && unanswered(shown)
                        && !self.wrote_since(entry, no),
                    released_ms: ask.released_ms,
                    cut: ask.cut,
                })
            })
            .collect()
    }

    /// Whether the author of `entry` has written to member `no` since.
    fn wrote_since(&self, entry: &Entry, no: No) -> bool {
        self.group
            .entries
            .iter()
            .rev()
            .take_while(|later| later.at_ms > entry.at_ms)
            .any(|later| later.from == entry.from && later.ask(no).is_some())
    }

    fn shown(&self, entry: &Entry, ask: &Ask, turns: &Turns) -> Shown {
        match &ask.state {
            AskState::Held(why) => Shown::Held(*why),
            AskState::Dropped(why) => Shown::Not(*why),
            AskState::Waiting => match self.text(entry) {
                Text::Here | Text::There => Shown::Queued(self.waits(ask.member)),
                Text::NotNow => Shown::Queued(Some(Waits::Away)),
                Text::Nowhere => Shown::NotDelivered,
            },
            AskState::InTurn { turn, .. } => match turns.get(turn.as_str()) {
                Some(turn) if turn.replied => Shown::Read,
                Some(turn) => match turn.state {
                    TurnState::Sending => Shown::Queued(None),
                    TurnState::Running => Shown::Read,
                    TurnState::NotConfirmed => Shown::NotConfirmed,
                    TurnState::Over(why) => Shown::NoAnswer(why),
                },
                None => Shown::NoAnswer(None),
            },
        }
    }

    fn state(&self, no: No) -> Option<State> {
        self.live.members.get(&no)?.state
    }

    /// What an ask of member `no` waits for.
    fn waits(&self, no: No) -> Option<Waits> {
        match self.state(no) {
            None => None,
            Some(State::Away) => Some(Waits::Away),
            Some(State::Not { why, resets_ms, .. }) => Some(Waits::For { why, resets_ms }),
            Some(State::Rest) => self.group.open_turn(no).map(|_| Waits::For {
                why: Why::Working,
                resets_ms: None,
            }),
        }
    }

    /// How each agent stands, in the order they joined.
    pub fn stands_now(&self) -> Vec<Stand> {
        self.group
            .agents()
            .map(|member| self.stand(member))
            .collect()
    }

    fn stand(&self, member: &Member) -> Stand {
        let no = member.no;
        let turn = self
            .group
            .open_turn(no)
            .filter(|turn| turn.state == TurnState::Running);
        let state = self.state(no);
        let (why, since_ms) = match state {
            Some(State::Not { why, since_ms, .. }) => (Some(why), since_ms),
            _ => (None, None),
        };
        let at_ms = turn.map(|turn| turn.at_ms);
        let (word, since_ms) = match (state, why) {
            (Some(State::Away), _) => (Word::Away, None),
            (_, Some(Why::Limit | Why::LimitUnknown)) => (Word::Limit, since_ms),
            (_, Some(Why::Approval)) if turn.is_some() => (Word::Approval, since_ms.or(at_ms)),
            (_, Some(Why::Question)) if turn.is_some() => (Word::Question, since_ms.or(at_ms)),
            _ if turn.is_some() => (Word::Working, at_ms),
            _ => (Word::Ready, None),
        };
        let mut asked_by: Vec<No> = Vec::new();
        for entry in turn.iter().flat_map(|turn| self.group.asked(&turn.id)) {
            if !asked_by.contains(&entry.from) {
                asked_by.push(entry.from);
            }
        }
        Stand {
            no,
            word,
            since_ms,
            asked_by,
            stops: turn.is_some_and(|turn| self.group.stopped(turn)),
        }
    }

    /// The group's row, as `reader` counts what has no answer.
    pub fn row(&self, reader: No) -> Row {
        let stands = self.stands_now();
        let count = |word: Word| stands.iter().filter(|stand| stand.word == word).count();
        let turns = self.turns();
        let held = |entry: &&Entry| {
            entry
                .asks
                .iter()
                .any(|ask| matches!(ask.state, AskState::Held(_)))
        };
        let (people, agents): (Vec<&Entry>, Vec<&Entry>) = self
            .group
            .entries
            .iter()
            .filter(held)
            .partition(|entry| self.group.person(entry.from).is_some());
        let queued: Vec<Option<Waits>> = self
            .group
            .entries
            .iter()
            .flat_map(|entry| entry.asks.iter().map(move |ask| (entry, ask)))
            .filter_map(|(entry, ask)| match self.shown(entry, ask, &turns) {
                Shown::Queued(waits) => Some(waits),
                _ => None,
            })
            .collect();
        let busy = |waits: &&Option<Waits>| waits.is_none_or(Waits::busy);
        let no_answer = self
            .group
            .agents()
            .filter(|member| {
                self.group
                    .entries
                    .iter()
                    .rev()
                    .filter(|entry| entry.from == reader)
                    .find_map(|entry| Some((entry, entry.ask(member.no)?)))
                    .is_some_and(|(entry, ask)| unanswered(self.shown(entry, ask, &turns)))
            })
            .count();
        let cards = stands.iter().filter_map(|stand| {
            matches!(stand.word, Word::Approval | Word::Question).then_some(Wait::Card {
                no: stand.no,
                since_ms: stand.since_ms?,
            })
        });
        let messages = people.iter().map(|entry| Wait::Held {
            entry: entry.id.clone(),
            since_ms: entry.at_ms,
        });
        let wait = cards.chain(messages).min_by_key(Wait::since_ms);
        let (approvals, questions) = (count(Word::Approval), count(Word::Question));
        let (limited, working) = (count(Word::Limit), count(Word::Working));
        let queued_busy = queued.iter().filter(busy).count();
        let works = working > 0 || queued_busy > 0;
        Row {
            sign: if approvals > 0 {
                Sign::Approval
            } else if questions > 0 || !people.is_empty() {
                Sign::Question
            } else if limited > 0 {
                Sign::Limit
            } else if works {
                Sign::Working
            } else {
                Sign::Ready
            },
            section: if wait.is_some() {
                Section::NeedsYou
            } else if works {
                Section::Working
            } else {
                Section::Review
            },
            approvals,
            questions,
            held_people: people.len(),
            held_agents: agents.len(),
            no_answer,
            limited,
            working,
            members: stands.len(),
            queued: queued.len(),
            queued_busy,
            wait,
            working_ms: stands
                .iter()
                .filter(|stand| stand.word == Word::Working)
                .filter_map(|stand| stand.since_ms)
                .min(),
        }
    }
}

/// Whether what became of an ask is no answer, and nobody's wish.
fn unanswered(shown: Shown) -> bool {
    match shown {
        Shown::NotConfirmed | Shown::NotDelivered => true,
        Shown::NoAnswer(why) => !matches!(why, Some(Ended::Stopped | Ended::Left)),
        _ => false,
    }
}
