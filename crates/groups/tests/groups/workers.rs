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
    pub no: No,
    /// The conversation it is for.
    pub chat: String,
    pub text: String,
    pub starts: bool,
    pub state: TurnState,
    pub why: Option<TurnEnd>,
    pub replies: Vec<TurnReply>,
    pub own_chat: bool,
    pub closed: bool,
}

pub struct Agent {
    pub at: usize,
    pub chat: usize,
    pub is: Is,
    /// Its computer can't be reached.
    pub off: bool,
    pub shared: bool,
    pub deleted: bool,
    pub member: Option<No>,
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
            chat: 0,
            is: Is::Resting,
            off: false,
            shared: false,
            deleted: false,
            member: None,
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
            if let Some(no) = self.member.filter(|no| *no != call.no) {
                return Answer::IsMember(no);
            }
            self.member = Some(call.no);
            return Answer::Joined {
                conversation: self.key(),
            };
        }
        if self.member != Some(call.no) {
            return Answer::NotMember;
        }
        match &call.what {
            What::Join { .. } => unreachable!(),
            What::Leave => {
                self.member = None;
                for turn in &mut self.turns {
                    if turn.state == TurnState::Waiting {
                        turn.state = TurnState::Cancelled;
                    }
                }
                Answer::Left
            }
            What::Turn { turn, text, starts } => {
                if !self.turns.iter().any(|got| got.id == *turn) {
                    if self.deleted {
                        return Answer::Refused(NoMember::Gone);
                    }
                    if call.agent != self.key() {
                        return Answer::Turn(self.read(turn, &[]));
                    }
                    self.turns.push(Got {
                        id: turn.clone(),
                        no: call.no,
                        chat: self.key(),
                        text: text.0.clone(),
                        starts: *starts,
                        state: TurnState::Waiting,
                        why: None,
                        replies: Vec::new(),
                        own_chat: false,
                        closed: false,
                    });
                }
                self.goes_on();
                Answer::Turn(self.read(turn, &[]))
            }
            What::Read { turn, have } => Answer::Turn(self.read(turn, have)),
            What::Stop { turn, only_waiting } => {
                if !self.turns.iter().any(|got| got.id == *turn) {
                    self.turns.push(Got {
                        id: turn.clone(),
                        no: call.no,
                        chat: self.key(),
                        text: String::new(),
                        starts: false,
                        state: TurnState::Cancelled,
                        why: None,
                        replies: Vec::new(),
                        own_chat: false,
                        closed: true,
                    });
                }
                let got = self.turns.iter_mut().find(|got| got.id == *turn).unwrap();
                match got.state {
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
        let Some(got) = self.turns.iter().find(|got| got.id == turn) else {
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
        let exited = self.is == Is::Exited;
        let mut turns = self.turns.iter_mut();
        let next = turns.find(|got| {
            got.state == TurnState::Waiting && got.chat == chat && (got.starts || !exited)
        });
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

    /// To another computer, with its turns.
    pub fn moves(&mut self) {
        self.member = None;
    }
}
