//! Made-up agents and their workers, which keep to the calls' contract
//! (docs/dev/plans/groups.md, "The calls between the two halves").

use vendetta_groups::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    Resting,
    /// At something of its own.
    Busy,
    Exited,
}

/// A turn as its member's worker has it.
#[derive(Clone, Debug)]
pub struct Got {
    pub id: String,
    /// The computer whose worker took it.
    pub here: usize,
    pub no: No,
    /// The conversation it is for.
    pub chat: String,
    pub text: String,
    pub starts: Starts,
    pub state: TurnState,
    pub why: Option<TurnEnd>,
    pub replies: Vec<TurnReply>,
    pub own_chat: bool,
    pub closed: bool,
}

impl Got {
    /// Its agent got it, so the transcript has it.
    fn has_it(&self) -> bool {
        !matches!(
            self.state,
            TurnState::Waiting | TurnState::Cancelled | TurnState::Refused
        )
    }
}

pub struct Agent {
    pub at: usize,
    /// Which of two computers its chat is at.
    pub here: usize,
    pub chat: usize,
    pub is: Is,
    /// Its computer can't be reached.
    pub off: bool,
    pub shared: bool,
    pub deleted: bool,
    /// The owner paused it as it exited.
    pub paused: bool,
    /// Its worker's log has not read the transcript whole that came with the chat.
    pub reading: bool,
    /// Its worker takes no turn, and lets it leave no group.
    pub refuses: bool,
    /// Who it is at each computer. One that its chat left keeps that.
    pub members: [Option<No>; 2],
    /// What the workers remember, and what the transcript has, which goes with the chat.
    pub turns: Vec<Got>,
    /// The turns its harness was handed, in order.
    pub given: Vec<Got>,
    /// How many replies one answer brings.
    pub page: usize,
}

impl Agent {
    pub fn new(at: usize) -> Self {
        Self {
            at,
            here: 0,
            chat: 0,
            is: Is::Resting,
            off: false,
            shared: false,
            deleted: false,
            paused: false,
            reading: false,
            refuses: false,
            members: [None; 2],
            turns: Vec::new(),
            given: Vec::new(),
            page: usize::MAX,
        }
    }

    pub fn key(&self) -> String {
        format!("agent-{}:{}", self.at, self.chat)
    }

    /// Which agent a conversation is of.
    pub fn of(key: &str) -> usize {
        let (at, _) = key["agent-".len()..].split_once(':').unwrap();
        at.parse().unwrap()
    }

    /// Who it is where its chat is.
    pub fn member(&self) -> Option<No> {
        self.members[self.here]
    }

    /// A turn as the transcript has it, else as this computer's worker remembers it.
    fn got(&self, turn: &str) -> Option<usize> {
        let find = |which: &dyn Fn(&Got) -> bool| {
            let mut turns = self.turns.iter();
            turns.position(|got| got.id == turn && which(got))
        };
        find(&|got| got.has_it()).or_else(|| find(&|got| got.here == self.here))
    }

    /// Remembers a turn that is given to nobody yet.
    fn takes(&mut self, call: &Call, turn: &str, text: &str, starts: Starts, state: TurnState) {
        self.turns.push(Got {
            id: turn.to_owned(),
            here: self.here,
            no: call.no,
            chat: self.key(),
            text: text.to_owned(),
            starts,
            state,
            why: None,
            replies: Vec::new(),
            own_chat: false,
            closed: state != TurnState::Waiting,
        });
    }

    /// Its line in the list of agents: whoever keeps a group hears when it changes.
    pub fn listing(&self) -> String {
        let turns = self.turns.iter().filter(|got| got.has_it());
        let turns: Vec<_> = turns.map(|got| (got.state, got.replies.len())).collect();
        let is = (self.here, self.chat, self.is, self.off, self.refuses);
        format!("{is:?} {} {} {turns:?}", self.shared, self.deleted)
    }

    pub fn running(&mut self) -> Option<&mut Got> {
        let mut turns = self.turns.iter_mut();
        turns.find(|turn| turn.state == TurnState::Running)
    }

    pub fn call(&mut self, call: &Call) -> Answer {
        if self.off {
            return Answer::Nothing;
        }
        if let What::Join { .. } = call.what {
            if self.deleted || self.shared {
                let why = if self.shared {
                    NoMember::Shared
                } else {
                    NoMember::Gone
                };
                return Answer::Refused(why);
            }
            if let Some(no) = self.member().filter(|no| *no != call.no) {
                return Answer::IsMember(no);
            }
            self.members[self.here] = Some(call.no);
            return Answer::Joined {
                conversation: self.key(),
            };
        }
        if self.member() != Some(call.no) {
            return Answer::NotMember;
        }
        if self.reading && call.what != What::Leave {
            return Answer::Nothing;
        }
        match &call.what {
            What::Join { .. } => unreachable!(),
            What::Leave if self.refuses => Answer::Refused(NoMember::Gone),
            What::Leave => {
                self.members[self.here] = None;
                for turn in &mut self.turns {
                    if turn.state == TurnState::Waiting {
                        turn.state = TurnState::Cancelled;
                    }
                }
                Answer::Left
            }
            What::Turn { turn, asks, starts } => {
                if self.got(turn).is_none() {
                    if self.deleted {
                        return Answer::Refused(NoMember::Gone);
                    }
                    if call.agent != self.key() {
                        return Answer::Turn(self.read(turn, &[]));
                    }
                    let state = match self.refuses {
                        true => TurnState::Refused,
                        false => TurnState::Waiting,
                    };
                    self.takes(call, turn, &asks.text(), *starts, state);
                }
                self.goes_on();
                Answer::Turn(self.read(turn, &[]))
            }
            What::Read { turn, have } => Answer::Turn(self.read(turn, have)),
            What::Stop { turn, only_waiting } => {
                if self.got(turn).is_none() {
                    self.takes(call, turn, "", Starts::No, TurnState::Cancelled);
                }
                let at = self.got(turn).unwrap();
                let got = &mut self.turns[at];
                match got.state {
                    TurnState::Refused => Answer::Stop(StopState::Cancelled),
                    TurnState::Waiting | TurnState::Cancelled => {
                        got.state = TurnState::Cancelled;
                        got.closed = true;
                        Answer::Stop(StopState::Cancelled)
                    }
                    state => {
                        if state == TurnState::Running && !only_waiting {
                            got.state = TurnState::Over;
                            got.why = Some(TurnEnd::Interrupted);
                        }
                        Answer::Stop(StopState::Given)
                    }
                }
            }
        }
    }

    fn read(&self, turn: &str, have: &[String]) -> TurnRead {
        let mut read = TurnRead {
            state: TurnState::Unknown,
            why: None,
            waits_for: None,
            resets_ms: None,
            conversation: self.key(),
            replies: Vec::new(),
            more: false,
            own_chat: false,
            closed: false,
        };
        let Some(got) = self.got(turn).map(|at| &self.turns[at]) else {
            return read;
        };
        let lacks = got
            .replies
            .iter()
            .filter(|reply| !have.contains(&reply.part));
        read.replies = lacks.cloned().collect();
        read.more = read.replies.len() > self.page;
        read.replies.truncate(self.page);
        read.state = got.state;
        read.why = got.why;
        read.own_chat = got.own_chat;
        read.closed = got.closed;
        read.waits_for = (got.state == TurnState::Waiting).then_some(if got.chat != self.key() {
            TurnWait::Cleared
        } else if self.is == Is::Exited {
            TurnWait::Exited
        } else {
            TurnWait::Working
        });
        read
    }

    /// Hands its harness the next turn, if it may.
    pub fn goes_on(&mut self) {
        let chat = self.key();
        if self.deleted || self.is == Is::Busy || self.running().is_some() {
            return;
        }
        let (exited, paused) = (self.is == Is::Exited, self.paused);
        let started = |starts| match starts {
            Starts::No => !exited,
            Starts::UnlessPaused => !exited || !paused,
            Starts::Always => true,
        };
        let mut turns = self.turns.iter_mut();
        let next = turns
            .find(|got| got.state == TurnState::Waiting && got.chat == chat && started(got.starts));
        if let Some(got) = next {
            got.state = TurnState::Running;
            self.is = Is::Resting;
            self.given.push(got.clone());
            // Nothing more comes of those before.
            let id = got.id.clone();
            for got in &mut self.turns {
                got.closed |= got.id != id && got.state == TurnState::Over;
            }
        }
    }

    /// A final reply of its last turn, also a late one.
    pub fn says(&mut self, at_ms: i64, text: &str) {
        let got = self.turns.iter_mut().rev();
        let got = got.filter(|got| matches!(got.state, TurnState::Running | TurnState::Over));
        let got = got.into_iter().next().expect("a turn of it");
        assert!(!got.closed, "nothing more comes of it");
        got.replies.push(TurnReply {
            part: format!("part-{}", got.replies.len()),
            at_ms,
            text: Words(text.to_owned()),
            cut: false,
            files: 0,
        });
    }

    /// Its turn is over.
    pub fn ends(&mut self, why: Option<TurnEnd>) {
        let got = self.running().expect("a turn of it runs");
        got.state = TurnState::Over;
        got.why = why;
        got.closed = matches!(
            why,
            Some(TurnEnd::Cleared | TurnEnd::Exited | TurnEnd::Deleted)
        );
    }

    /// Whatever it is at ends for good.
    fn leaves_all(&mut self, why: TurnEnd) {
        if self.running().is_some() {
            self.ends(Some(why));
        }
        for got in &mut self.turns {
            got.closed |= got.state == TurnState::Over;
        }
    }

    pub fn clears(&mut self) {
        self.leaves_all(TurnEnd::Cleared);
        self.chat += 1;
    }

    pub fn exits(&mut self) {
        self.leaves_all(TurnEnd::Exited);
        self.is = Is::Exited;
    }

    /// The owner deletes its chat.
    pub fn is_deleted(&mut self) {
        self.leaves_all(TurnEnd::Deleted);
        self.deleted = true;
        for got in &mut self.turns {
            if got.state == TurnState::Waiting {
                got.state = TurnState::Cancelled;
                got.why = Some(TurnEnd::Deleted);
                got.closed = true;
            }
        }
    }

    /// The owner closes it: what waited for it is cancelled.
    pub fn is_closed(&mut self) {
        self.exits();
        for got in &mut self.turns {
            if got.state == TurnState::Waiting {
                got.state = TurnState::Cancelled;
                got.closed = true;
            }
        }
    }

    /// To the other computer, with its transcript. What waited is cancelled where it was.
    pub fn moves(&mut self) {
        for got in &mut self.turns {
            if got.state == TurnState::Waiting {
                got.state = TurnState::Cancelled;
                got.why = Some(TurnEnd::Moved);
                got.closed = true;
            }
        }
        self.here = 1 - self.here;
    }
}
