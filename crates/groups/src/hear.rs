//! What members' workers say: how a member stands, what became of its turns,
//! and what it wrote.

use crate::act::drop_asks;
use crate::event::{Call, Found, Now, Position, Read, State, Unread};
use crate::keeper::{Keeper, Text, id};
use crate::model::*;
use vendetta_protocol::rpc::groups::{Place, TurnStarted, Why};

impl Keeper {
    pub(crate) fn stands(&mut self, no: No, state: State) {
        let runs = self.group.open_turn(no).is_some();
        let Some(standing) = self.live.members.get_mut(&no) else {
            return;
        };
        let away = |state: Option<State>| matches!(state, None | Some(State::Away));
        // Back again, or a turn that may be over: there may be more to read.
        standing.more |= away(standing.state) || (runs && standing.state != Some(state));
        if standing.failed != state.why() {
            standing.failed = None;
        }
        standing.state = Some(state);
        standing.heard = true;
    }

    pub(crate) fn no_answer(&mut self, call: &Call) {
        if !self.live.out.remove(call) {
            return;
        }
        let no = match call {
            Call::Turn(turn) | Call::Stop(turn) => self.group.turn(turn).map(|turn| turn.member),
            Call::Read(no) => Some(*no),
        };
        if let Some(standing) = no.and_then(|no| self.live.members.get_mut(&no)) {
            standing.state = None;
            standing.more = true;
        }
    }

    /// A member whose worker says it is none.
    pub(crate) fn gone(&mut self, now: &mut Now, no: No, why: Why, to: Option<Place>) {
        if self.group.is_agent(no) {
            let why = Some(why);
            self.leaves(now, no, no, Kind::Left { why, to }, Dropped::Left);
        }
    }

    fn has_exited(&self, no: No) -> bool {
        let state = self.live.members.get(&no).and_then(|one| one.state);
        state.and_then(State::why) == Some(Why::Exited)
    }

    /// An agent's ask never starts an agent that has exited: with nobody
    /// else's beside it that will, it is held for the owner.
    pub(crate) fn hold_exited(&mut self, no: No) {
        if !self.has_exited(no) || self.group.open_turn(no).is_some() {
            return;
        }
        let word = |entry: &Entry| {
            let ask = entry.ask(no).filter(|ask| ask.state == AskState::Waiting)?;
            Some(self.group.word(entry, ask))
        };
        if self
            .waiting(no)
            .into_iter()
            .any(|entry| word(entry).flatten().is_some())
        {
            return;
        }
        let agents = self.group.entries.iter();
        let agents = agents.filter(|entry| word(entry) == Some(None));
        let agents: Vec<String> = agents.map(|entry| entry.id.clone()).collect();
        for held in agents {
            if let Some(entry) = self.group.entry_mut(&held)
                && let Some(ask) = entry.asks.iter_mut().rev().find(|ask| ask.member == no)
            {
                ask.state = AskState::Held(Held::Exited);
            }
            self.tell_held(&held);
        }
    }

    pub(crate) fn started(&mut self, now: &mut Now, id: &str, answer: &TurnStarted) {
        self.live.out.remove(&Call::Turn(id.to_owned()));
        let Some(turn) = self.group.turn(id) else {
            return;
        };
        if turn.state != TurnState::Sending {
            return;
        }
        let no = turn.member;
        if answer.rejected {
            self.rejected(now, id, no, answer);
        } else if answer.taken {
            self.taken(id);
            self.more(no);
            self.runs(no);
        } else if let Some(turn) = self.group.turn_mut(id) {
            turn.state = TurnState::NotConfirmed;
            self.more(no);
        }
    }

    /// A turn started a member that was last told to have exited.
    fn runs(&mut self, no: No) {
        let Some(standing) = self.live.members.get_mut(&no) else {
            return;
        };
        if standing.state.and_then(State::down).is_some() && !standing.heard {
            standing.state = Some(State::not(Why::Working));
        }
    }

    fn more(&mut self, no: No) {
        if let Some(standing) = self.live.members.get_mut(&no) {
            standing.more = true;
        }
    }

    /// The member has the turn: it read what the prompt said.
    fn taken(&mut self, id: &str) {
        let Some(turn) = self.group.turn_mut(id) else {
            return;
        };
        turn.state = TurnState::Running;
        let (no, at_ms) = (turn.member, turn.at_ms);
        if let Some(member) = self.group.member_mut(no) {
            member.read_ms = member.read_ms.max(at_ms);
        }
    }

    /// Nothing was sent, or ever will be under this id: what it asked waits
    /// again, but not past a Stop, nor for one who has left meanwhile.
    fn unsent(&mut self, id: &str, stopped: bool) {
        let authors: Vec<No> = self.group.asked(id).map(|entry| entry.from).collect();
        let left: Vec<(No, Dropped)> = authors
            .into_iter()
            .filter_map(|no| Some((no, self.group.left(no)?)))
            .collect();
        for entry in &mut self.group.entries {
            let left = left.iter().find(|(no, _)| *no == entry.from);
            for ask in entry.asks.iter_mut().filter(|ask| ask.turn() == Some(id)) {
                ask.cut = false;
                ask.state = match left {
                    _ if stopped => AskState::Dropped(Dropped::Stopped),
                    Some((_, why)) if ask.released_ms.is_none() => AskState::Dropped(*why),
                    _ => AskState::Waiting,
                };
            }
        }
        self.group.turns.retain(|turn| turn.id != id);
    }

    fn rejected(&mut self, now: &mut Now, id: &str, no: No, answer: &TurnStarted) {
        let turn = self.group.turn(id);
        let stopped = turn.is_some_and(|turn| self.group.stopped(turn));
        // Written before a clear that has been followed since.
        let old = turn.is_some_and(|turn| turn.at_ms < self.group.cleared_ms(no));
        let word = self
            .group
            .asked(id)
            .filter_map(|entry| {
                let ask = entry.asks.iter().find(|ask| ask.turn() == Some(id))?;
                self.group.word(entry, ask)
            })
            .max();
        self.unsent(id, stopped || answer.reason == Some(Why::Stopped));
        let Some(standing) = self.live.members.get_mut(&no) else {
            return;
        };
        let why = answer.reason.unwrap_or(Why::NoInput);
        let down = standing.state.and_then(State::down);
        let state = State::Not {
            why,
            resets_ms: answer.resets_ms,
            since_ms: None,
        };
        match why {
            // Nothing kept it from this turn: its worker never saw it before.
            Why::Stopped | Why::Unsent => {}
            Why::NotMember | Why::Place | Why::Master | Why::Shared | Why::NoTranscripts => {
                self.gone(now, no, why, None);
            }
            Why::Conversation if old => {}
            // It goes on where its transcript leads.
            Why::Conversation => {
                standing.state = Some(state);
                standing.more = true;
            }
            Why::Files => standing.state = Some(state),
            // What was told since is newer than this answer.
            _ if standing.heard && down.is_none() => {}
            // It was to start, and would not.
            Why::Exited | Why::Paused if word.is_some() => {
                standing.failed = down.or(Some(why));
                standing.state = Some(state);
            }
            _ if standing.heard => {}
            _ => standing.state = Some(state),
        }
    }

    pub(crate) fn unwritten(&mut self, id: &str, entries: &[(String, Unread)]) {
        self.live.out.remove(&Call::Turn(id.to_owned()));
        let Some(turn) = self.group.turn(id) else {
            return;
        };
        if turn.state != TurnState::Sending {
            return;
        }
        let stopped = self.group.stopped(turn);
        self.unsent(id, stopped);
        for (entry, unread) in entries {
            match unread {
                Unread::Now => {
                    self.live.texts.insert(entry.clone(), Text::NotNow);
                }
                Unread::Gone => self.gone_text(entry),
            }
        }
    }

    /// An entry's text can be read no more: a message's sender may still have
    /// it, a reply was only where it was said.
    fn gone_text(&mut self, id: &str) {
        self.live.texts.remove(id);
        let Some(entry) = self.group.entry_mut(id) else {
            return;
        };
        if entry.kind != Kind::Message {
            drop_asks(&mut entry.asks, Dropped::Gone, |_| true);
            return;
        }
        let turns = entry.asks.iter().filter_map(Ask::turn);
        let turns: Vec<String> = turns.map(str::to_owned).collect();
        for turn in turns {
            if let Some(turn) = self.group.turn_mut(&turn) {
                turn.prompt = None;
            }
        }
    }

    pub(crate) fn was_stopped(&mut self, id: &str, over: bool) {
        if !self.live.out.remove(&Call::Stop(id.to_owned())) {
            return;
        }
        self.live.stopped.insert(id.to_owned());
        let Some(turn) = self.group.turn_mut(id) else {
            return;
        };
        if over && turn.state == TurnState::NotConfirmed {
            turn.state = TurnState::Over(Some(Ended::Stopped));
        }
        let no = turn.member;
        self.more(no);
    }

    /// Takes in what was read, and from where to read on, in one: so a reply
    /// lands once.
    pub(crate) fn read(&mut self, now: &mut Now, read: Read) {
        let no = read.no;
        let Some(member) = self.group.member(no).filter(|member| !member.left) else {
            return;
        };
        let at = Position {
            conversation: member.conversation.clone(),
            cursor: member.cursor.clone(),
        };
        // An answer that came before, or from a conversation since left.
        if at != read.from {
            return;
        }
        self.live.out.remove(&Call::Read(no));
        for found in read.found {
            self.found(now, no, found);
        }
        let moved = read.next.conversation != at.conversation;
        if let Some(member) = self.group.member_mut(no) {
            member.conversation = read.next.conversation;
            member.cursor = read.next.cursor;
        }
        if let Some(standing) = self.live.members.get_mut(&no) {
            standing.more |= read.more;
            let why = standing.state.and_then(State::why);
            if moved && why == Some(Why::Conversation) {
                standing.state = Some(State::Rest);
            }
        }
    }

    fn found(&mut self, now: &mut Now, no: No, found: Found) {
        match found {
            Found::Prompt { turn, reference } => {
                self.shows_up(no, &turn);
                if self.group.turn(&turn).is_some_and(|turn| turn.member == no) {
                    let record = self.group.record(*reference);
                    if let Some(turn) = self.group.turn_mut(&turn) {
                        turn.prompt = Some(record);
                    }
                }
            }
            Found::Reply {
                turn,
                reference,
                size,
                named,
            } => {
                self.shows_up(no, &turn);
                let record = self.group.record(*reference);
                self.lands(now, no, &turn, record, size, named);
            }
            Found::Elsewhere { turn, reference } => {
                self.shows_up(no, &turn);
                let kind = Kind::Elsewhere(self.group.record(*reference));
                let entry = self.reply(now, no, &turn, kind, 0);
                // The owner hears of it from that chat.
                let tell: Vec<Tell> = self
                    .answers(&turn)
                    .filter(|tell| tell.to != OWNER)
                    .collect();
                if let Some(entry) = self.group.entry_mut(&entry) {
                    entry.tell = tell;
                }
            }
            Found::Over { turn, why } => {
                self.shows_up(no, &turn);
                self.over(no, Some(&turn), why);
            }
            Found::Cleared { key, conversation } => {
                self.over(no, None, Some(Ended::Cleared));
                self.happens(now, no, Kind::Cleared, vec![no]);
                if let Some(member) = self.group.member_mut(no) {
                    member.address.key = key;
                    member.conversation = conversation;
                    member.read_ms = 0;
                }
            }
        }
    }

    /// A turn's line stands in the transcript: it was taken, whatever its
    /// start was answered. One nobody saw taken runs once nothing else does.
    fn shows_up(&mut self, no: No, id: &str) {
        let free = self.group.open_turn(no).is_none();
        let takes = self.group.turn(id).is_some_and(|turn| {
            turn.member == no
                && (turn.state == TurnState::Sending
                    || (turn.state == TurnState::NotConfirmed && free))
        });
        if takes {
            self.taken(id);
        }
    }

    /// Ends a member's turn, or all it is on.
    fn over(&mut self, no: No, id: Option<&str>, why: Option<Ended>) {
        let stopped = self.group.member(no).map_or(0, |member| member.stopped_ms);
        for turn in &mut self.group.turns {
            let ends = match id {
                Some(id) => turn.id == id && !matches!(turn.state, TurnState::Over(_)),
                // One not answered yet may never have been sent.
                None => turn.state == TurnState::Running,
            };
            if ends && turn.member == no {
                let stop = (turn.at_ms < stopped).then_some(Ended::Stopped);
                turn.state = TurnState::Over(why.or(stop));
            }
        }
    }

    /// Who hears that `turn` was answered: the owner and people it asked for.
    fn answers(&self, turn: &str) -> impl Iterator<Item = Tell> + use<> {
        let mut asked: Vec<No> = Vec::new();
        for entry in self.group.asked(turn) {
            if self.group.is_reader(entry.from) && !asked.contains(&entry.from) {
                asked.push(entry.from);
            }
        }
        asked.into_iter().map(|to| Tell {
            to,
            why: Told::Answer,
        })
    }

    /// Puts an agent's reply in the timeline, to the newest it was asked.
    fn reply(&mut self, now: &mut Now, no: No, turn: &str, kind: Kind, size: usize) -> String {
        let entry = Entry {
            id: id(now),
            at_ms: self.group.at(now.ms),
            from: no,
            kind,
            to: Vec::new(),
            send: None,
            re: self
                .group
                .asked(turn)
                .next_back()
                .map(|entry| entry.id.clone()),
            size,
            files: Vec::new(),
            asks: Vec::new(),
            tell: Vec::new(),
        };
        let id = entry.id.clone();
        self.group.entries.push(entry);
        if let Some(turn) = self.group.turn_mut(turn) {
            turn.replied = true;
        }
        id
    }

    fn lands(
        &mut self,
        now: &mut Now,
        no: No,
        turn: &str,
        record: Record,
        size: usize,
        mut named: Vec<No>,
    ) {
        named.retain(|other| {
            *other != no && (self.group.is_agent(*other) || self.group.is_reader(*other))
        });
        // What was begun before a Stop asks nobody, nor does a turn too old to
        // be known.
        let asks = self
            .group
            .turn(turn)
            .is_some_and(|turn| turn.member == no && !self.group.stopped(turn));
        let mut tell: Vec<Tell> = self.answers(turn).collect();
        for to in named.iter().filter(|to| self.group.is_reader(**to)) {
            if !tell.iter().any(|tell| tell.to == *to) {
                tell.push(Tell {
                    to: *to,
                    why: Told::Named,
                });
            }
        }
        let asked: Vec<Ask> = named
            .iter()
            .filter(|to| asks && self.group.is_agent(**to))
            .copied()
            .collect::<Vec<No>>()
            .into_iter()
            .map(|to| self.agent_asks(to))
            .collect();
        let others = self
            .group
            .turns
            .iter()
            .any(|other| other.open() && other.id != turn);
        let id = self.reply(now, no, turn, Kind::Reply(record), size);
        if let Some(entry) = self.group.entry_mut(&id) {
            entry.to = named;
            entry.asks = asked;
        }
        let waits = self
            .group
            .entries
            .iter()
            .flat_map(|entry| &entry.asks)
            .any(|ask| ask.state == AskState::Waiting);
        if !others && !waits && !tell.iter().any(|tell| tell.to == OWNER) {
            tell.push(Tell {
                to: OWNER,
                why: Told::Last,
            });
        }
        if let Some(entry) = self.group.entry_mut(&id) {
            entry.tell = tell;
        }
        self.tell_held(&id);
    }

    /// An agent's ask of another: held when it would start one that has
    /// exited, or when agents asked enough since the owner last wrote.
    fn agent_asks(&mut self, member: No) -> Ask {
        let state = if self.has_exited(member) {
            AskState::Held(Held::Exited)
        } else if self.group.agent_asks >= AGENT_ASKS {
            AskState::Held(Held::Agents)
        } else {
            self.group.agent_asks += 1;
            AskState::Waiting
        };
        Ask {
            member,
            state,
            released_ms: None,
            cut: false,
        }
    }
}
