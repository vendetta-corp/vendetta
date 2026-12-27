//! Command mode's line on one device, beside its voice loop: which priority
//! cards are announced as they arrive and which the owner set aside, what a
//! word that always works does, an approval answered by voice read back and
//! sent once its cancel window passes, and when the tick plays while the
//! Master thinks. An approval is allowed only where all of it was on screen or
//! said: one out of sight comes to the screen first. Words are for what waited
//! as they began. The app owns the timers, the voice and the buttons, and knows
//! what is in sight: each call returns what it should do (`CommandAction`).
use crate::command::{self, CardKind, CommandWord, PriorityCard, Subject};
use serde::Serialize;
use std::collections::{HashSet, VecDeque};

/// The voice loop's phase, as both apps' voice modes name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum VoicePhase {
    Listening,
    Sending,
    Waiting,
    Speaking,
    Muted,
    Paused,
    NeedsScreen,
}

impl VoicePhase {
    pub fn read(name: &str) -> VoicePhase {
        match name {
            "sending" => VoicePhase::Sending,
            "waiting" => VoicePhase::Waiting,
            "speaking" => VoicePhase::Speaking,
            "muted" => VoicePhase::Muted,
            "paused" => VoicePhase::Paused,
            "needsScreen" => VoicePhase::NeedsScreen,
            _ => VoicePhase::Listening,
        }
    }

    fn thinking(self) -> bool {
        matches!(self, VoicePhase::Sending | VoicePhase::Waiting)
    }
}

/// What the app does for the line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum CommandAction {
    /// Something arrived the owner did not ask for: said after an earcon.
    Announce {
        id: String,
        text: String,
    },
    Say {
        id: String,
        text: String,
    },
    Mute {
        on: bool,
    },
    Repeat,
    StopReading,
    /// Ends the Master's turn, as Stop does.
    StopMaster,
    /// Ends command mode.
    Leave,
    /// Brings a card to the screen, all of it to be read there.
    Show {
        topic: String,
        message: String,
    },
    /// Presses a card's button on its message.
    Press {
        topic: String,
        message: String,
        button: command::CardButton,
    },
    /// Starts or stops the soft tick.
    Tick {
        on: bool,
    },
}

/// An answer by voice on its way: read back, then sent once `left_ms` pass
/// while nothing holds it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PendingAnswer {
    pub card: PriorityCard,
    pub allow: bool,
    pub left_ms: f64,
    pub total_ms: f64,
    /// The read-back is being read: the countdown starts after it.
    pub reading: bool,
    pub read_id: String,
}

/// How long an answer by voice waits for "cancel", unless a test says.
pub const CANCEL_MS: f64 = 3000.0;

/// An approval as it waits at one moment.
#[derive(Clone, Debug, PartialEq)]
struct Waiting {
    topic: String,
    message: String,
    title: String,
}

/// What waits, what is open and what is in sight at one moment, to tell which approval a word is for.
#[derive(Clone, Debug, Default, PartialEq)]
struct Moment {
    /// Newest first.
    approvals: Vec<Waiting>,
    /// The one the line has just asked about.
    asked: Option<String>,
    looking_at: Option<String>,
    /// Those that can be read and answered on the screen, by message.
    seen: Vec<String>,
}

impl Moment {
    /// Which of the approvals "allow" or "deny" answers: by its name, else the one just asked
    /// about, else as `command::subject` tells.
    fn subject(&self, named: &str) -> Subject {
        let asked = |one: &Waiting| Some(&one.message) == self.asked.as_ref();
        if named.is_empty()
            && let Some(at) = self.approvals.iter().position(asked)
        {
            return Subject::One(at);
        }
        let pairs: Vec<(&str, &str)> = self
            .approvals
            .iter()
            .map(|one| (one.topic.as_str(), one.title.as_str()))
            .collect();
        command::subject(&pairs, self.looking_at.as_deref(), named)
    }

    /// Whether they are for `card`.
    fn meant(&self, named: &str, card: &PriorityCard) -> bool {
        matches!(self.subject(named), Subject::One(at) if self.approvals[at].message == card.message)
    }

    fn sees(&self, card: &PriorityCard) -> bool {
        self.seen.contains(&card.message)
    }
}

/// Turns whose words can still be on their way, a few to spare.
const TURNS: usize = 4;

#[derive(Debug, Default)]
pub struct Line {
    cancel_ms: f64,
    /// How long before speech was noticed its first word may have begun.
    lag_ms: f64,
    /// What waited since then, each from when it was noted until the next.
    noted: VecDeque<(f64, Moment)>,
    /// What waited as the newest turns' words began, by turn.
    began: VecDeque<(u32, Moment)>,
    /// Cards waiting now, newest first.
    cards: Vec<PriorityCard>,
    /// Cards already shown when first seen: spoken only when new.
    announced: HashSet<String>,
    /// Cards older than the newest message when the line opened are shown, never announced.
    since: i64,
    /// Cards the owner set aside ("Back to call") until another arrives.
    set_aside: HashSet<String>,
    /// The card last answered or brought to the screen by voice or key: it stays there until
    /// another arrives or it is set aside.
    front: Option<String>,
    /// The line asked for `front`'s "allow" again, now that it can be read, beside the chat open then:
    /// that word is meant for it, unless another chat was opened since.
    asked_beside: Option<Option<String>>,
    pending: Option<PendingAnswer>,
    /// Stop silenced the tick until the Master's next turn.
    hushed: bool,
    ticking: bool,
    closed: bool,
    /// Makes each said text's id its own.
    said: u64,
}

impl Line {
    /// `cancel_ms`: how long an answer by voice waits for "cancel". `lag_ms`: how long before the
    /// app notices speech its first word may have begun.
    pub fn new(cancel_ms: f64, lag_ms: f64) -> Line {
        Line {
            cancel_ms,
            lag_ms,
            ..Line::default()
        }
    }

    /// Opens the line: what waits now is shown, never announced. `newest`
    /// is the newest message's time of any chat.
    pub fn start(&mut self, newest: i64, cards: Vec<PriorityCard>) {
        self.since = newest;
        self.announced
            .extend(cards.iter().map(|card| card.message.clone()));
        self.cards = cards;
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.pending = None;
        self.ticking = false;
    }

    pub fn cards(&self) -> &[PriorityCard] {
        &self.cards
    }

    pub fn pending(&self) -> Option<&PendingAnswer> {
        self.pending.as_ref()
    }

    /// The card that takes the screen: the one whose answer is on its way, the one brought there,
    /// else the newest not set aside.
    pub fn shown_card(&self) -> Option<&PriorityCard> {
        let pending = self.pending.as_ref().map(|pending| &pending.card.message);
        let first = pending.or(self.front.as_ref());
        self.cards
            .iter()
            .find(|card| Some(&card.message) == first)
            .or_else(|| {
                let mut cards = self.cards.iter();
                cards.find(|card| !self.set_aside.contains(&card.message))
            })
    }

    /// Back to the call: the cards now waiting stay aside until a new one comes, one whose answer
    /// is on its way once that went or was cancelled.
    pub fn set_aside(&mut self) {
        self.show_first(None);
        self.set_aside
            .extend(self.cards.iter().map(|card| card.message.clone()));
    }

    fn show_first(&mut self, card: Option<&PriorityCard>) {
        self.front = card.map(|card| card.message.clone());
        self.asked_beside = None;
    }

    /// After every frame, with the cards now: new ones are announced (and
    /// bring back those set aside); an answer whose card went, answered
    /// elsewhere, or asks something else now, is dropped.
    pub fn update(&mut self, cards: Vec<PriorityCard>) -> Vec<CommandAction> {
        let mut out = Vec::new();
        if self.closed {
            return out;
        }
        for card in cards.iter().rev() {
            if !self.announced.insert(card.message.clone()) {
                continue;
            }
            self.set_aside.clear();
            self.show_first(None);
            if card.ts > self.since {
                out.push(CommandAction::Announce {
                    id: format!("priority-{}", card.message),
                    text: card.announcement.clone(),
                });
            }
        }
        if let Some(PendingAnswer { card, .. }) = &self.pending {
            let same = |now: &PriorityCard| {
                (&now.message, &now.code, &now.allow, &now.deny)
                    == (&card.message, &card.code, &card.allow, &card.deny)
            };
            if !cards.iter().any(same) {
                self.pending = None;
            }
        }
        self.cards = cards;
        out
    }

    /// The voice loop's phase: the tick plays while the Master thinks, until
    /// the first word is read or Stop.
    pub fn phase(&mut self, phase: VoicePhase) -> Vec<CommandAction> {
        if phase.thinking() {
            if self.hushed || self.ticking || self.closed {
                return vec![];
            }
            self.ticking = true;
            return vec![CommandAction::Tick { on: true }];
        }
        self.hushed = false;
        self.untick()
    }

    fn untick(&mut self) -> Vec<CommandAction> {
        if !std::mem::take(&mut self.ticking) {
            return vec![];
        }
        vec![CommandAction::Tick { on: false }]
    }

    /// Stop ended the Master's turn: the tick stops until its next one.
    pub fn hush(&mut self) -> Vec<CommandAction> {
        self.hushed = true;
        self.untick()
    }

    /// A reading ended: a read-back's countdown starts. One dropped before the owner heard any of
    /// it (`heard` false) takes its answer with it.
    pub fn read(&mut self, id: &str, heard: bool) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        if pending.read_id != id {
            return;
        }
        if heard {
            pending.reading = false;
        } else {
            self.pending = None;
        }
    }

    fn moment(&self, looking_at: Option<&str>, seen: &[String]) -> Moment {
        let asked = self.asked_beside.as_ref();
        let asked = asked.filter(|beside| looking_at.is_none() || looking_at == beside.as_deref());
        let waiting = |card: PriorityCard| Waiting {
            topic: card.topic,
            message: card.message,
            title: card.title,
        };
        Moment {
            approvals: self.approvals().into_iter().map(waiting).collect(),
            asked: asked.and(self.front.clone()),
            looking_at: looking_at.map(str::to_owned),
            seen: seen.to_vec(),
        }
    }

    /// Notes what waits at `now_ms`, `seen` in sight, for the words that begin then. The app calls
    /// it as the line opens and every `COMMAND_NOTE_MS` while it is open.
    pub fn note(&mut self, now_ms: f64, looking_at: Option<&str>, seen: &[String]) {
        let now = self.moment(looking_at, seen);
        if self.noted.back().is_none_or(|(_, last)| *last != now) {
            self.noted.push_back((now_ms, now));
        }
        let word = now_ms - self.lag_ms;
        while self.noted.get(1).is_some_and(|(at, _)| *at <= word) {
            self.noted.pop_front();
        }
    }

    /// Speech was noticed in `turn`: its words are for what waited as they began, for nothing when
    /// the line was not open that long.
    pub fn speech_began(
        &mut self,
        turn: u32,
        now_ms: f64,
        looking_at: Option<&str>,
        seen: &[String],
    ) {
        self.note(now_ms, looking_at, seen);
        if self.began.iter().any(|(known, _)| *known == turn) {
            return;
        }
        let word = now_ms - self.lag_ms;
        let then = self.noted.front().filter(|(at, _)| *at <= word);
        let then = then.map(|(_, moment)| moment.clone()).unwrap_or_default();
        self.began.push_back((turn, then));
        if self.began.len() > TURNS {
            self.began.pop_front();
        }
    }

    /// A short utterance: what it does when it was a word that always works,
    /// none when it is for the Master. `turn`: the one it was said in, for "allow"
    /// and "deny" are for what they would have answered as it began (`speech_began`),
    /// never for what came while they were said and made out. `master_busy`: the
    /// Master runs, or what was said is on its way to it. `seen`: the approvals
    /// whose card stands on screen, by message.
    pub fn heard(
        &mut self,
        text: &str,
        turn: u32,
        looking_at: Option<&str>,
        master_busy: bool,
        seen: &[String],
    ) -> Option<Vec<CommandAction>> {
        let heard = command::heard(text)?;
        Some(match heard.word {
            CommandWord::Mute => vec![CommandAction::Mute { on: true }],
            CommandWord::Unmute => vec![CommandAction::Mute { on: false }],
            CommandWord::Repeat => vec![CommandAction::Repeat],
            CommandWord::Stop => {
                // An answer on its way stops too: said over its read-back, "stop" is for it.
                let cancelled = self.cancel(true);
                let mut out = vec![CommandAction::StopReading];
                if master_busy {
                    out.extend(self.hush());
                    out.push(CommandAction::StopMaster);
                }
                let said = |action: &CommandAction| *action != CommandAction::StopReading;
                out.extend(cancelled.into_iter().filter(said));
                out
            }
            CommandWord::End => vec![CommandAction::Leave],
            CommandWord::Cancel if self.pending.is_some() => self.cancel(true),
            CommandWord::Cancel => vec![CommandAction::Say {
                id: "nothing-to-cancel".to_owned(),
                text: "Nothing to cancel.".to_owned(),
            }],
            CommandWord::Allow | CommandWord::Deny => {
                let allow = heard.word == CommandWord::Allow;
                self.by_voice(allow, &heard.rest, turn, looking_at, seen)
            }
        })
    }

    /// While muted nothing is sent, but "unmute" said on its own still lifts it.
    pub fn heard_while_muted(text: &str) -> bool {
        command::heard(text).is_some_and(|heard| heard.word == CommandWord::Unmute)
    }

    /// Approval cards, newest first.
    pub fn approvals(&self) -> Vec<PriorityCard> {
        self.cards
            .iter()
            .filter(|card| card.kind == CardKind::Approval)
            .cloned()
            .collect()
    }

    fn next(&mut self) -> u64 {
        self.said += 1;
        self.said
    }

    /// "allow" or "deny": the subject's answer is read back and goes after the cancel window;
    /// never an ambiguous one. Its card comes to the screen, the countdown on it; one to allow that
    /// was neither there nor can be said whole is only shown, to be read and allowed again, and so
    /// is one the words were not begun for.
    fn by_voice(
        &mut self,
        allow: bool,
        named: &str,
        turn: u32,
        looking_at: Option<&str>,
        seen: &[String],
    ) -> Vec<CommandAction> {
        let approvals = self.approvals();
        let now = self.moment(looking_at, seen);
        let began = self.began.iter().find(|(known, _)| *known == turn);
        let began = began.map(|(_, moment)| moment.clone()).unwrap_or_default();
        let subject = now.subject(named);
        let Subject::One(at) = subject else {
            let id = match subject {
                Subject::None => "no-approval".to_owned(),
                _ => format!("ambiguous-{}", self.next()),
            };
            let text = command::unanswered_text(&approvals, &subject).unwrap_or_default();
            return vec![CommandAction::Say { id, text }];
        };
        let card = approvals[at].clone();
        let meant = began.meant(named, &card);
        let in_sight = now.sees(&card) && began.sees(&card);
        let mut out = Vec::new();
        // Another approval's answer that had not gone yet makes way for this one, and the owner is told.
        let mut left = String::new();
        if let Some(pending) = self.pending.take() {
            if pending.reading {
                out.push(CommandAction::StopReading);
            }
            if pending.card.message != card.message {
                left = format!("{} still waits. ", pending.card.title);
            }
        }
        self.show_first(Some(&card));
        if !in_sight {
            out.push(show(&card));
        }
        if if allow { &card.allow } else { &card.deny }.is_none() {
            out.push(CommandAction::Say {
                id: "no-answer".to_owned(),
                text: format!("{left}{}", no_button(&card, allow)),
            });
            return out;
        }
        if !meant || (allow && !in_sight && !card.said) {
            self.asked_beside = Some(looking_at.map(str::to_owned));
            let text = match (card.said, allow) {
                (true, _) => card.announcement,
                (false, true) => format!("{} Read it, then say allow.", card.announcement),
                (false, false) => format!("{} Read it, then say deny.", card.announcement),
            };
            let id = format!("unread-{}-{}", card.message, self.next());
            let text = format!("{left}{text}");
            out.push(CommandAction::Say { id, text });
            return out;
        }
        let read_id = format!("readback-{}-{}", card.message, self.next());
        let text = command::read_back(&card, allow, in_sight || !allow);
        let text = format!("{left}{text}");
        self.pending = Some(PendingAnswer {
            card,
            allow,
            left_ms: self.cancel_ms,
            total_ms: self.cancel_ms,
            reading: true,
            read_id: read_id.clone(),
        });
        out.push(CommandAction::Say { id: read_id, text });
        out
    }

    /// The approval "allow" or "deny" would answer, pressed at once as its button is where its
    /// card is in sight; one out of sight comes to the screen instead. What to do, and what to
    /// tell the owner when nothing was answered.
    pub fn answer_subject(
        &mut self,
        allow: bool,
        looking_at: Option<&str>,
        seen: &[String],
    ) -> (Vec<CommandAction>, Option<String>) {
        let approvals = self.approvals();
        let now = self.moment(looking_at, seen);
        let subject = now.subject("");
        let Subject::One(at) = subject else {
            return (vec![], command::unanswered_text(&approvals, &subject));
        };
        let card = approvals[at].clone();
        if !now.sees(&card) {
            self.show_first(Some(&card));
            return (vec![show(&card)], Some(READ_IT.to_owned()));
        }
        match self.answer(&card, allow) {
            Some(press) => (vec![press], None),
            None => (vec![], Some(no_button(&card, allow))),
        }
    }

    /// The countdown's step of `ms`: it waits while the read-back is read,
    /// and while the owner speaks (`heard`) or what they said is being
    /// matched (`on_way`), whatever the line reads meanwhile. Once it runs
    /// out, the answer goes.
    pub fn step(
        &mut self,
        ms: f64,
        phase: VoicePhase,
        heard: bool,
        on_way: bool,
    ) -> Vec<CommandAction> {
        let Some(pending) = &mut self.pending else {
            return vec![];
        };
        let held = pending.reading
            || on_way
            || phase == VoicePhase::Sending
            || (heard && matches!(phase, VoicePhase::Listening | VoicePhase::Waiting));
        if held {
            return vec![];
        }
        pending.left_ms = (pending.left_ms - ms).max(0.0);
        if pending.left_ms > 0.0 {
            return vec![];
        }
        let Some(pending) = self.pending.take() else {
            return vec![];
        };
        self.answer(&pending.card, pending.allow)
            .into_iter()
            .collect()
    }

    /// The card's own Allow or Deny, pressed from this device.
    pub fn answer(&mut self, card: &PriorityCard, allow: bool) -> Option<CommandAction> {
        let button = if allow { &card.allow } else { &card.deny }.clone()?;
        Some(self.press(card, button))
    }

    /// One of a question's one-press answers, or an approval's button: an
    /// answer on its way for the card goes with it.
    pub fn press(&mut self, card: &PriorityCard, button: command::CardButton) -> CommandAction {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.card.message == card.message)
        {
            self.pending = None;
        }
        CommandAction::Press {
            topic: card.topic.clone(),
            message: card.message.clone(),
            button,
        }
    }

    /// Stops the answer on its way; by voice, it says so.
    pub fn cancel(&mut self, spoken: bool) -> Vec<CommandAction> {
        let Some(pending) = self.pending.take() else {
            return vec![];
        };
        let mut out = Vec::new();
        if pending.reading {
            out.push(CommandAction::StopReading);
        }
        if spoken {
            out.push(CommandAction::Say {
                id: "cancelled".to_owned(),
                text: format!("Cancelled. {} still waits.", pending.card.title),
            });
        }
        out
    }
}

/// What a key says that found its card out of sight.
const READ_IT: &str = "Read the card, then answer.";

fn show(card: &PriorityCard) -> CommandAction {
    CommandAction::Show {
        topic: card.topic.clone(),
        message: card.message.clone(),
    }
}

fn no_button(card: &PriorityCard, allow: bool) -> String {
    if card.allow.is_none() && card.deny.is_none() && card.call.is_none() {
        return format!("Open {}'s chat to answer its plan.", card.title);
    }
    if allow {
        return format!(
            "Not all of {}'s request shows here. Open its chat to allow it.",
            card.title
        );
    }
    format!("{}'s dialog has no deny button.", card.title)
}
