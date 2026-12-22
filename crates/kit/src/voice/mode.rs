//! Voice mode: a hands-free conversation with one agent. It listens, sends
//! what was said as a voice note, reads the agent's replies aloud, and
//! listens again. The app owns the microphone, the recognizer and the voice;
//! it tells the engine what happened and does what each call returns
//! (`Action`), in order. Everything is read from the chat after every frame,
//! never from the order frames arrive in. As iOS did it.
use crate::chat::{self, Chat};
use crate::models::{AgentState, Delivery, Format, Message, Sender};
use crate::voice::read::narration_text;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};

/// An utterance this short (seconds) may be a word that always works.
pub const WORD_SECONDS: f64 = 6.0;
pub const REFUSED_NOTICE: &str = "That voice note didn't go through.";
pub const APPROVAL_NOTICE: &str = "The agent needs your approval in its terminal.";
pub const QUESTION_NOTICE: &str = "The agent has a question for you on screen.";

/// What voice mode reads of the chat.
pub trait VoiceChat {
    /// A chat's messages, oldest first.
    fn messages(&self, topic: Option<&str>) -> &[Message];
    /// The agent's own state: a manager whose team works is idle itself.
    fn agent(&self, topic: &str) -> Option<AgentState>;
    /// What the chat reads aloud of a message.
    fn spoken(&self, message: &Message) -> String;
}

impl VoiceChat for Chat {
    fn messages(&self, topic: Option<&str>) -> &[Message] {
        self.list(&chat::key(topic))
    }

    fn agent(&self, topic: &str) -> Option<AgentState> {
        self.state.topics.get(topic).map(|t| own(t.state))
    }

    fn spoken(&self, message: &Message) -> String {
        self.spoken_text(message.topic.as_deref(), &message.id, true)
    }
}

/// An agent's own state: idle while only its team works.
pub fn own(state: AgentState) -> AgentState {
    if state == AgentState::TeamWorking {
        AgentState::Idle
    } else {
        state
    }
}

/// Whether a question is not answered yet.
fn asks(question: &Message) -> bool {
    question.question.as_ref().is_none_or(|q| !q.resolved)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum VoiceModePhase {
    Listening,
    Sending,
    Waiting,
    Speaking,
    Paused,
    /// The agent asks a question or needs approval, which takes the screen.
    NeedsScreen,
    /// Nothing is heard or sent; replies wait to be read on unmute.
    Muted,
}

/// What the app does, in order, after a call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum VoiceModeAction {
    /// The phase changed.
    Phase {
        phase: VoiceModePhase,
    },
    /// Starts a turn of the microphone; then `mic_started` with `attempt`.
    StartMic {
        attempt: u32,
    },
    /// Drops the turn.
    CancelMic,
    /// Voice mode ended: the microphone goes.
    CloseMic,
    /// The turn so far as a note, with the words the device heard; then
    /// `finished`. `short`: it may be a word, worth waiting for its words.
    FinishMic {
        short: bool,
    },
    /// Listens for the owner speaking over what is read.
    Monitor {
        on: bool,
    },
    /// The device's word recognition: a turn begins (`keep`: with speech being
    /// heard, which stays), it opens on the microphone, or it closes.
    WordsBegin {
        keep: bool,
    },
    WordsOpen,
    WordsClose,
    /// Speech began, in a turn or over a reading: `turn` tells its words from others'.
    SpeechBegan {
        turn: u32,
    },
    /// The device's cue that a turn is heard.
    Heard,
    /// The microphone didn't start: the app says why.
    MicFailed,
    StopSpeaker,
    /// Reads `text` aloud; the server's voice reads `server`.
    Speak {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        topic: Option<String>,
        text: String,
        server: String,
    },
    /// Plays the tone before a reading; then `tone_done` with `attempt`.
    Tone {
        attempt: u32,
    },
    /// Vendetta transcribes the note; then `transcribed`.
    Transcribe,
    /// A short utterance's words, said in `turn`: then `intercepted`, whether they were handled here.
    Intercept {
        text: String,
        turn: u32,
    },
    /// Sends the note, or what it said as text; then `posted`.
    SendVoice,
    SendText {
        text: String,
    },
    /// A reading ended: read through or stopped, or gone while it still waited (`heard` false).
    Read {
        id: String,
        heard: bool,
    },
    /// What the device recognized while muted.
    HeardWhileMuted {
        text: String,
    },
    /// Calls `listen_muted` now, after what came before it.
    ListenMuted,
}

/// How a conversation differs from a turn-by-turn one: command mode's open line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct VoiceModeOptions {
    /// An open line: replies nobody asked for are read as they arrive, after
    /// a tone, never over the owner; what arrives while they speak or while
    /// muted waits its turn instead of staying only on screen.
    pub continuous: bool,
    /// While the agent works, the line still listens.
    pub overhear: bool,
    /// Speaking over a reading stops it and takes the turn.
    pub barge_in: bool,
    /// A tone comes before a reply the owner did not prompt and an agent that needs them.
    pub earcon: bool,
    /// Command mode: a reply is read without the agent lines that show as its rows.
    pub narrows: bool,
    /// Vendetta transcribes a short note where the device hears no words.
    pub transcribe: bool,
    /// A short utterance's words may be handled here instead of sent.
    pub intercept: bool,
    /// Muted, the device still recognizes words, for "unmute".
    pub listen_muted: bool,
}

/// What voice mode shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct VoiceModeView {
    pub phase: VoiceModePhase,
    /// Speech began in this turn.
    pub heard: bool,
    /// Something the owner said is still being made out or sent, whatever the line does meanwhile.
    pub on_way: bool,
    /// When the last note went (ms), for how long the agent has been at it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<f64>,
    /// What waits to be read: while muted, the count the line shows.
    pub waiting: u32,
    /// What is being read now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading_text: Option<String>,
    /// Something was read, so Repeat has something.
    pub can_repeat: bool,
    /// Every reading's ID, in order, for tests.
    pub read: Vec<String>,
}

/// The notes watched for a refusal: the newest, and those sent just before it.
const NOTES_WATCHED: usize = 8;

/// Which of the agent's messages answer the owner's last voice note, read
/// from the chat as it is after each frame: the order in which the note's
/// echo, the agent's state, its progress, and its reply arrive does not
/// matter, nor does a reply that first came blank and was edited, or a
/// history refresh that brings messages again.
#[derive(Clone, Debug, Default)]
pub struct VoiceTurn {
    /// The note's client ID; none before the first.
    pub note: Option<String>,
    /// The agent ran since the note was sent, so its going quiet means done.
    pub saw_running: bool,
    handled: HashSet<String>,
    /// The newest notes whose refusal was not said, oldest first.
    watched: VecDeque<String>,
}

impl VoiceTurn {
    /// `keep` holds on to what was taken before, for a conversation that also
    /// reads replies nobody asked for.
    pub fn sent(&mut self, client_id: &str, keep: bool) {
        self.note = Some(client_id.to_owned());
        if !keep {
            self.handled.clear();
        }
        self.saw_running = false;
        if self.watched.len() == NOTES_WATCHED {
            self.watched.pop_front();
        }
        self.watched.push_back(client_id.to_owned());
    }

    /// The note as the chat holds it: the local copy, then the server's.
    pub fn note_message<'a>(
        &self,
        chat: &'a dyn VoiceChat,
        topic: Option<&str>,
    ) -> Option<&'a Message> {
        Self::sent_message(chat, topic, self.note.as_deref()?)
    }

    fn sent_message<'a>(
        chat: &'a dyn VoiceChat,
        topic: Option<&str>,
        note: &str,
    ) -> Option<&'a Message> {
        chat.messages(topic)
            .iter()
            .rev()
            .find(|m| m.client_id.as_deref() == Some(note) && m.from == Sender::Owner)
    }

    /// The oldest note Vendetta refused or failed, each once.
    pub fn refused(&mut self, chat: &dyn VoiceChat, topic: Option<&str>) -> Option<String> {
        let at = self.watched.iter().position(|note| {
            Self::sent_message(chat, topic, note)
                .is_some_and(|m| matches!(m.delivery, Some(Delivery::Rejected | Delivery::Failed)))
        })?;
        self.watched.remove(at)
    }

    /// The agent's replies to the note not yet taken, oldest first: final
    /// replies with something to read, and questions. Each is taken once.
    pub fn replies<'a>(
        &mut self,
        chat: &'a dyn VoiceChat,
        topic: Option<&str>,
    ) -> Vec<&'a Message> {
        let Some(note) = self.note_message(chat, topic) else {
            return Vec::new();
        };
        let list = chat.messages(topic);
        let Some(index) = list.iter().rposition(|m| m.id == note.id) else {
            return Vec::new();
        };
        let since = note.ts;
        self.take(chat, list[index + 1..].iter(), since)
    }

    /// The agent's replies after `since` (a message time) not yet taken,
    /// prompted or not: what an open line reads as it arrives. Each is taken once.
    pub fn arrived<'a>(
        &mut self,
        chat: &'a dyn VoiceChat,
        topic: Option<&str>,
        since: i64,
    ) -> Vec<&'a Message> {
        let list = chat.messages(topic);
        self.take(chat, list.iter().filter(|m| m.ts > since), since)
    }

    fn take<'a>(
        &mut self,
        chat: &dyn VoiceChat,
        list: impl Iterator<Item = &'a Message>,
        since: i64,
    ) -> Vec<&'a Message> {
        let mut due = Vec::new();
        for message in list {
            if message.from != Sender::Agent || self.handled.contains(&message.id) {
                continue;
            }
            // A transcript copy older than the note answers something else.
            if message.history && message.ts < since {
                continue;
            }
            match message.format {
                // One already answered asks nothing.
                Format::Question if !asks(message) => continue,
                Format::Question => {}
                Format::Progress | Format::ProgressCard | Format::ProgressUpdate => continue,
                // A blank reply may be filled by an edit: looked at again then.
                _ if chat.spoken(message).is_empty() => continue,
                _ => {}
            }
            self.handled.insert(message.id.clone());
            due.push(message);
        }
        due
    }
}

/// What waits its turn to be read: a reply, or a line of voice mode's own.
/// A reply nobody asked for, and a notice that an agent needs the owner,
/// come after a tone.
#[derive(Clone, Debug, PartialEq)]
enum Reading {
    Reply {
        id: String,
        unprompted: bool,
    },
    Notice {
        id: String,
        text: String,
        kind: Notice,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Notice {
    /// An agent needs the owner.
    Priority,
    /// Says what became of what the owner said (`say`).
    Answer,
    /// A note did not go through.
    Refusal,
}

impl Reading {
    fn id(&self) -> &str {
        match self {
            Reading::Reply { id, .. } | Reading::Notice { id, .. } => id,
        }
    }

    fn is_priority(&self) -> bool {
        matches!(
            self,
            Reading::Notice {
                kind: Notice::Priority,
                ..
            }
        )
    }

    fn is_refusal(&self) -> bool {
        matches!(
            self,
            Reading::Notice {
                kind: Notice::Refusal,
                ..
            }
        )
    }

    fn is_answer(&self) -> bool {
        matches!(
            self,
            Reading::Notice {
                kind: Notice::Answer,
                ..
            }
        )
    }
}

/// What the microphone was started for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mic {
    Listen,
    Overhear,
    Muted,
}

/// What was said, on its way to the agent or handled here.
#[derive(Clone, Debug, PartialEq)]
enum Said {
    /// The microphone is closing the turn.
    Finishing {
        overheard: bool,
        short: bool,
        turn: u32,
    },
    /// What the device heard while muted.
    FinishingMuted,
    Transcribing {
        overheard: bool,
        turn: u32,
    },
    Intercepting {
        overheard: bool,
        otherwise: Post,
    },
    Posting {
        overheard: bool,
    },
}

/// What the agent waits for at the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wants {
    Approval,
    Answer,
}

#[derive(Clone, Debug, PartialEq)]
enum Post {
    Voice,
    Text(String),
}

/// A turn the owner finished, as it was when its microphone went.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    overheard: bool,
    short: bool,
    turn: u32,
}

pub struct VoiceMode {
    topic: Option<String>,
    options: VoiceModeOptions,
    phase: VoiceModePhase,
    heard: bool,
    sent_at: Option<f64>,
    turn: VoiceTurn,
    queue: VecDeque<Reading>,
    reading: Option<Reading>,
    reading_text: Option<String>,
    last: Option<Reading>,
    read: Vec<String>,
    /// The turn's number, bumped by each new one, so a start or a tone that finishes late is dropped.
    listening: u32,
    mic: Option<(u32, Mic)>,
    /// The reading waiting on its tone.
    after_tone: Option<(u32, VoiceModeAction)>,
    said: Option<Said>,
    /// The turn being recorded ended after this many seconds of speech, while the one before was
    /// still on its way: it goes once that one has gone (`send_due`).
    due: Option<f64>,
    /// A due turn whose microphone went: the app holds what it recorded, and no microphone opens
    /// until it has gone.
    kept: Option<Kept>,
    /// A call or Siri has the sound: muted meanwhile, no microphone opens at all.
    interrupted: bool,
    /// Muted by that, not by the owner.
    held: bool,
    /// The question that waits for the owner, until its card closes or the agent goes on.
    asked: Option<String>,
    /// What the owner was last sent to the screen for, and the question's card if it had one.
    sent_to: Option<(Wants, Option<String>)>,
    /// The agent waits for the owner at the screen.
    wanted: bool,
    /// The agent was seen to stop, or to wait at its question, since it asked.
    seen_waiting: bool,
    seen_asking: bool,
    /// A question the agent stopped at with its card still open, which may close yet.
    left: Option<String>,
    /// The card closed, and the agent does not show as working on yet.
    answered: bool,
    /// An open line reads what arrives after the newest message there was when it opened.
    since: i64,
    /// The agent works and the line listens all the same (`overhear`).
    overhearing: bool,
    words_opened: bool,
    ended: bool,
    out: Vec<VoiceModeAction>,
}

impl VoiceMode {
    pub fn new(topic: Option<String>, options: VoiceModeOptions) -> Self {
        VoiceMode {
            topic,
            options,
            phase: VoiceModePhase::Listening,
            heard: false,
            sent_at: None,
            turn: VoiceTurn::default(),
            queue: VecDeque::new(),
            reading: None,
            reading_text: None,
            last: None,
            read: Vec::new(),
            listening: 0,
            mic: None,
            after_tone: None,
            said: None,
            due: None,
            kept: None,
            interrupted: false,
            held: false,
            asked: None,
            sent_to: None,
            wanted: false,
            seen_waiting: false,
            seen_asking: false,
            left: None,
            answered: false,
            since: 0,
            overhearing: false,
            words_opened: false,
            ended: false,
            out: Vec::new(),
        }
    }

    pub fn view(&self) -> VoiceModeView {
        VoiceModeView {
            phase: self.phase,
            heard: self.heard,
            on_way: self.due.is_some()
                || self.kept.is_some()
                || self
                    .said
                    .as_ref()
                    .is_some_and(|said| *said != Said::FinishingMuted),
            sent_at: self.sent_at,
            waiting: self.queue.len() as u32
                + u32::from(self.phase == VoiceModePhase::Muted && self.wanted),
            reading_text: self.reading_text.clone(),
            can_repeat: self.last.is_some(),
            read: self.read.clone(),
        }
    }

    pub fn phase(&self) -> VoiceModePhase {
        self.phase
    }

    /// The last note's client ID.
    pub fn note(&self) -> Option<&str> {
        self.turn.note.as_deref()
    }

    fn done(&mut self) -> Vec<VoiceModeAction> {
        std::mem::take(&mut self.out)
    }

    fn agent(&self, chat: &dyn VoiceChat) -> Option<AgentState> {
        self.topic.as_deref().and_then(|t| chat.agent(t))
    }

    // MARK: Calls

    /// `now_ms`: the time, for an open line that reads only what arrives from now.
    pub fn start(&mut self, chat: &dyn VoiceChat, now_ms: f64) -> Vec<VoiceModeAction> {
        if self.options.continuous {
            let newest = chat
                .messages(self.topic.as_deref())
                .iter()
                .map(|m| m.ts)
                .max();
            self.since = newest.unwrap_or(now_ms as i64);
        }
        if let Some(wants) = self.wants(chat) {
            self.wanted = true;
            self.take_screen(wants);
        } else {
            self.listen(chat);
        }
        self.done()
    }

    pub fn end(&mut self) -> Vec<VoiceModeAction> {
        self.ended = true;
        self.overhearing = false;
        self.due = None;
        self.kept = None;
        self.listening += 1;
        self.out.push(VoiceModeAction::WordsClose);
        self.out.push(VoiceModeAction::CloseMic);
        self.out.push(VoiceModeAction::StopSpeaker);
        self.done()
    }

    /// The microphone went, as when headphones come off: the turn it recorded starts over on the
    /// next. One the owner had finished still goes: the app holds what it recorded of it.
    pub fn mic_lost(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        if self.ended || self.interrupted || self.kept.is_some() {
            return self.done();
        }
        self.keep_due();
        match self.phase {
            _ if self.kept.is_some() => self.set(VoiceModePhase::Sending),
            VoiceModePhase::Listening => self.start_turn(Mic::Listen),
            VoiceModePhase::Waiting if self.overhearing => self.start_turn(Mic::Overhear),
            VoiceModePhase::Muted => self.listen_muted_in(),
            _ => {}
        }
        // What waited for the owner to finish waits no longer.
        self.update_in(chat);
        self.done()
    }

    /// The device stopped what was being read, as when headphones come off: it is read again.
    pub fn voice_lost(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        if self.phase == VoiceModePhase::Speaking
            && !self.ended
            && let Some(reading) = self.reading.take()
        {
            self.queue.push_front(reading);
            self.listening += 1;
            self.out.push(VoiceModeAction::StopSpeaker);
            self.read_next(chat);
        }
        self.done()
    }

    /// A phone call or Siri took the microphone and the voice (`on`), or gave them back: muted
    /// meanwhile, unless the owner had muted the line. A turn they had finished still goes.
    pub fn interrupted(&mut self, chat: &dyn VoiceChat, on: bool) -> Vec<VoiceModeAction> {
        if self.ended {
            return self.done();
        }
        if on {
            if self.interrupted {
                return self.done();
            }
            self.interrupted = true;
            self.held = self.phase != VoiceModePhase::Muted;
            if self.held {
                self.keep_due();
                self.mute();
            } else {
                self.listening += 1;
                self.cancel_mic();
            }
            return self.done();
        }
        let was = std::mem::take(&mut self.interrupted);
        if std::mem::take(&mut self.held) {
            self.unmute(chat);
        } else if was {
            self.listen_muted_in();
        } else if self.phase == VoiceModePhase::Paused {
            // The owner had taken the line back before there was a microphone.
            self.listen(chat);
        }
        self.done()
    }

    /// The microphone started a turn, or could not; `recognizes`: the
    /// device hears words itself in it.
    pub fn mic_started(
        &mut self,
        attempt: u32,
        ok: bool,
        recognizes: bool,
    ) -> Vec<VoiceModeAction> {
        // A newer start is pending: it settles the microphone.
        let Some((_, why)) = self.mic.filter(|(a, _)| *a == attempt) else {
            return self.done();
        };
        self.mic = None;
        let current = attempt == self.listening;
        if ok && self.ended {
            // Voice mode ended while the microphone started: the close went before it was open.
            self.out.push(VoiceModeAction::CloseMic);
            return self.done();
        }
        if ok && !current {
            // Cancelled while it started: the cancel found nothing open.
            self.cancel_mic();
            if self.phase == VoiceModePhase::Speaking && self.options.barge_in {
                // The cancel took the listening for the owner over a reading with it.
                self.out.push(VoiceModeAction::Monitor { on: true });
            }
        }
        match why {
            Mic::Listen => {
                if ok && !self.words_opened {
                    self.words_opened = true;
                    self.out.push(VoiceModeAction::WordsOpen);
                }
                if !ok && current && self.phase == VoiceModePhase::Listening {
                    self.set(VoiceModePhase::Paused);
                    self.out.push(VoiceModeAction::MicFailed);
                }
            }
            Mic::Overhear => {
                if !ok && current {
                    self.overhearing = false;
                    self.out.push(VoiceModeAction::MicFailed);
                }
            }
            Mic::Muted => {
                // Without the device's own recognition there are no words to hear: the microphone stays off.
                if ok && current && self.phase == VoiceModePhase::Muted && !recognizes {
                    self.cancel_mic();
                }
            }
        }
        self.done()
    }

    /// Speech began in this turn, or went on after the pause that ended it while it waits its turn.
    pub fn heard(&mut self) -> Vec<VoiceModeAction> {
        if (self.heard || self.phase == VoiceModePhase::Muted) && self.due.take().is_some() {
            return self.done();
        }
        if self.phase == VoiceModePhase::Listening
            || (self.phase == VoiceModePhase::Waiting && self.overhearing)
        {
            if !self.heard {
                // What the device made out before is no part of the turn: it was said over what waited then.
                self.out.push(VoiceModeAction::WordsBegin { keep: true });
            }
            self.heard = true;
            self.speech_began();
            self.out.push(VoiceModeAction::Heard);
        }
        self.done()
    }

    /// The owner stopped speaking, or the turn reached its longest; `elapsed`
    /// seconds of speech in it.
    pub fn input_ended(&mut self, elapsed: f64) -> Vec<VoiceModeAction> {
        self.send(elapsed);
        self.done()
    }

    /// Sends what was said so far without waiting for a pause.
    pub fn send_now(&mut self, elapsed: f64) -> Vec<VoiceModeAction> {
        if self.phase == VoiceModePhase::Listening {
            self.send(elapsed);
        }
        self.done()
    }

    /// The microphone closed the turn: `note`, whether it holds anything;
    /// `words`, what the device recognized, none where it recognizes nothing.
    pub fn finished(
        &mut self,
        chat: &dyn VoiceChat,
        note: bool,
        words: Option<String>,
    ) -> Vec<VoiceModeAction> {
        let words = words.map(|w| w.trim().to_owned());
        match self.said.take() {
            Some(Said::FinishingMuted) => {
                if let Some(text) = words.filter(|w| !w.is_empty()) {
                    self.out.push(VoiceModeAction::HeardWhileMuted { text });
                }
                self.out.push(VoiceModeAction::ListenMuted);
            }
            Some(Said::Finishing {
                overheard,
                short,
                turn,
            }) => {
                if !note {
                    if !self.ended {
                        self.resume_after(chat, overheard, false);
                        self.update_in(chat);
                    }
                } else if self.ended {
                    // What was said goes even though voice mode ended as the recording closed.
                    self.out.push(VoiceModeAction::SendVoice);
                } else if self.options.intercept && short && words.is_some() {
                    match words.filter(|w| !w.is_empty()) {
                        Some(text) => {
                            self.said = Some(Said::Intercepting {
                                overheard,
                                otherwise: Post::Voice,
                            });
                            self.out.push(VoiceModeAction::Intercept { text, turn });
                        }
                        None => self.post(Post::Voice, overheard),
                    }
                } else if self.options.intercept && short && self.options.transcribe {
                    self.said = Some(Said::Transcribing { overheard, turn });
                    self.out.push(VoiceModeAction::Transcribe);
                } else {
                    self.post(Post::Voice, overheard);
                }
            }
            other => self.said = other,
        }
        if self.phase == VoiceModePhase::Speaking && self.options.barge_in && !self.ended {
            // The turn held the microphone the owner is heard with over the reading.
            self.out.push(VoiceModeAction::Monitor { on: true });
        }
        self.send_due();
        self.done()
    }

    /// What Vendetta transcribed of the note; none when it could not.
    pub fn transcribed(&mut self, text: Option<String>) -> Vec<VoiceModeAction> {
        let Some(Said::Transcribing { overheard, turn }) = self.said.clone() else {
            return self.done();
        };
        self.said = None;
        let text = text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        match text {
            // What was said goes even though voice mode ended: once transcribed, as that text.
            Some(text) if self.ended => self.out.push(VoiceModeAction::SendText { text }),
            None if self.ended => self.out.push(VoiceModeAction::SendVoice),
            Some(text) => {
                self.said = Some(Said::Intercepting {
                    overheard,
                    otherwise: Post::Text(text.clone()),
                });
                self.out.push(VoiceModeAction::Intercept { text, turn });
            }
            None => self.post(Post::Voice, overheard),
        }
        self.done()
    }

    /// Whether the words were handled here; else what was said goes.
    pub fn intercepted(&mut self, chat: &dyn VoiceChat, handled: bool) -> Vec<VoiceModeAction> {
        let Some(Said::Intercepting {
            overheard,
            otherwise,
        }) = self.said.clone()
        else {
            return self.done();
        };
        self.said = None;
        if !handled {
            self.post(otherwise, overheard);
        } else if !self.ended && self.phase == VoiceModePhase::Sending {
            // A word handled here may have the line speak, mute, or end: else it listens on.
            self.resume_after(chat, overheard, true);
            self.update_in(chat);
        }
        self.send_due();
        self.done()
    }

    /// The send went with `client_id`, or could not go.
    pub fn posted(
        &mut self,
        chat: &dyn VoiceChat,
        client_id: Option<String>,
        now_ms: f64,
    ) -> Vec<VoiceModeAction> {
        let overheard = match self.said.take() {
            Some(Said::Posting { overheard }) => overheard,
            other => {
                self.said = other;
                return self.done();
            }
        };
        if self.ended {
            return self.done();
        }
        let Some(client_id) = client_id else {
            self.resume_after(chat, overheard, false);
            self.update_in(chat);
            self.send_due();
            return self.done();
        };
        self.turn.sent(&client_id, self.options.continuous);
        self.left = None;
        self.answered = false;
        self.sent_at = Some(now_ms);
        if !self.taken() {
            self.wait();
        }
        self.update_in(chat);
        self.send_due();
        self.done()
    }

    /// The tone before a reading played.
    pub fn tone_done(&mut self, attempt: u32) -> Vec<VoiceModeAction> {
        if let Some((waiting, speak)) = self.after_tone.take() {
            if waiting == attempt {
                self.say_now(attempt, speak);
            } else {
                self.after_tone = Some((waiting, speak));
            }
        }
        self.done()
    }

    /// A reading ended: the next, or listen again unless the agent works on.
    pub fn spoke(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        self.spoke_in(chat);
        self.done()
    }

    /// The owner spoke over the reader: it stops, and their turn goes on.
    pub fn barged_in(&mut self) -> Vec<VoiceModeAction> {
        if self.phase != VoiceModePhase::Speaking || self.ended {
            return self.done();
        }
        self.drop_replies();
        let stopped = self.reading.take();
        self.reading_text = None;
        self.listening += 1;
        self.speech_began();
        self.out.push(VoiceModeAction::StopSpeaker);
        if let Some(stopped) = stopped {
            self.read_out(&stopped);
        }
        self.heard = true;
        self.out.push(VoiceModeAction::WordsBegin { keep: true });
        self.set(VoiceModePhase::Listening);
        self.done()
    }

    /// Muted, nothing is heard or sent, and replies wait to be read on
    /// unmute; what was being read is read again then.
    pub fn set_muted(&mut self, chat: &dyn VoiceChat, on: bool) -> Vec<VoiceModeAction> {
        // Their word on it outlives an interruption.
        self.held = false;
        self.interrupted &= on;
        if self.ended || on == (self.phase == VoiceModePhase::Muted) {
            return self.done();
        }
        if on {
            self.kept = None;
            self.mute();
        } else {
            self.unmute(chat);
        }
        self.done()
    }

    /// Muted, the device still recognizes words on its own, for "unmute"; nothing goes anywhere.
    pub fn listen_muted(&mut self) -> Vec<VoiceModeAction> {
        self.listen_muted_in();
        self.done()
    }

    /// Reads the last reading again, unless the owner is speaking; asked for by voice, once what
    /// they said since has gone.
    pub fn repeat(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        let asked = matches!(self.said, Some(Said::Intercepting { .. }));
        let blocked = matches!(
            self.phase,
            VoiceModePhase::Muted | VoiceModePhase::NeedsScreen
        ) || (self.owner_speaks() && !asked);
        let Some(mut again) = self.last.clone().filter(|_| !self.ended && !blocked) else {
            return self.done();
        };
        if let Reading::Reply { unprompted, .. } = &mut again {
            *unprompted = false;
        }
        if self.owner_speaks() {
            self.queue.push_front(again);
            return self.done();
        }
        self.listening += 1;
        self.cancel_mic();
        self.out.push(VoiceModeAction::StopSpeaker);
        self.queue.push_front(again);
        self.read_next(chat);
        self.done()
    }

    /// An agent needs the owner: read at once, after a tone, but never over
    /// the owner (it waits for the end of what they are saying); it cuts in
    /// on a reply being read, which is read again after it.
    pub fn announce(
        &mut self,
        chat: &dyn VoiceChat,
        id: String,
        text: String,
    ) -> Vec<VoiceModeAction> {
        if self.ended {
            return self.done();
        }
        let notice = Reading::Notice {
            id,
            text,
            kind: Notice::Priority,
        };
        let after = self
            .queue
            .iter()
            .position(|r| !r.is_priority())
            .unwrap_or(self.queue.len());
        if self.phase == VoiceModePhase::Speaking {
            if matches!(self.reading, Some(Reading::Notice { .. })) {
                self.queue.insert(after, notice);
                return self.done();
            }
            if let Some(reading) = self.reading.take() {
                self.queue.push_front(reading);
            }
            self.queue.push_front(notice);
            self.listening += 1;
            self.out.push(VoiceModeAction::StopSpeaker);
            self.read_next(chat);
            return self.done();
        }
        self.queue.insert(after, notice);
        if self.phase == VoiceModePhase::Muted {
            return self.done();
        }
        let free = matches!(
            self.phase,
            VoiceModePhase::Listening | VoiceModePhase::Waiting | VoiceModePhase::Paused
        );
        if free && !self.owner_speaks() {
            self.listening += 1;
            if self.phase == VoiceModePhase::Listening {
                self.cancel_mic();
            }
            self.read_next(chat);
        }
        // The owner is speaking, or what they said is on its way: read once it is.
        self.done()
    }

    /// Reads `text` now, in answer to what the owner just said: a read-back,
    /// or which approvals wait. What they have said since goes first; muted, it waits for unmute.
    pub fn say(&mut self, chat: &dyn VoiceChat, id: String, text: String) -> Vec<VoiceModeAction> {
        if self.ended {
            return self.done();
        }
        self.queue.push_front(Reading::Notice {
            id,
            text,
            kind: Notice::Answer,
        });
        // The owner is speaking, muted the line, or is at the screen: read once they are back.
        if self.owner_speaks()
            || matches!(
                self.phase,
                VoiceModePhase::Muted | VoiceModePhase::NeedsScreen
            )
        {
            return self.done();
        }
        if let Some(cut) = self.reading.take() {
            self.read_out(&cut);
        }
        self.listening += 1;
        if self.phase == VoiceModePhase::Listening {
            self.cancel_mic();
        }
        self.out.push(VoiceModeAction::StopSpeaker);
        self.read_next(chat);
        self.done()
    }

    /// Skip: what is being read, or about to be after its tone, goes; the
    /// next reading follows, else the line listens.
    pub fn skip(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        if self.phase == VoiceModePhase::Speaking {
            // Bumped first, so a reading still waiting on its tone never starts.
            self.listening += 1;
            self.out.push(VoiceModeAction::StopSpeaker);
            self.spoke_in(chat);
        }
        self.done()
    }

    /// Stops what is being read, as "stop" does: the line listens, or waits on the agent. An
    /// answer to the owner that waits to be read goes too.
    pub fn stop_reading(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        while let Some(at) = self.queue.iter().position(Reading::is_answer) {
            if let Some(answer) = self.queue.remove(at) {
                self.out.push(VoiceModeAction::Read {
                    id: answer.id().to_owned(),
                    heard: false,
                });
            }
        }
        if self.phase != VoiceModePhase::Speaking {
            return self.done();
        }
        let stopped = self.reading.take();
        self.reading_text = None;
        self.listening += 1;
        self.out.push(VoiceModeAction::StopSpeaker);
        if let Some(stopped) = stopped {
            self.read_out(&stopped);
        }
        if self.options.continuous {
            self.queue.retain(|r| r.is_priority() || r.is_refusal());
        }
        if self.queue.is_empty() {
            self.after_reading(chat);
        } else {
            self.read_next(chat);
        }
        self.done()
    }

    /// After every frame: reads the agent's new replies to the last note,
    /// says when it was refused, and listens again once the agent is done.
    pub fn update(&mut self, chat: &dyn VoiceChat) -> Vec<VoiceModeAction> {
        self.update_in(chat);
        self.done()
    }

    // MARK: The loop

    fn set(&mut self, new: VoiceModePhase) {
        if self.phase == VoiceModePhase::Speaking && new != VoiceModePhase::Speaking {
            self.out.push(VoiceModeAction::Monitor { on: false });
        }
        if self.overhearing && new != VoiceModePhase::Waiting && new != VoiceModePhase::Sending {
            // Leaving the agent's turn: what was being overheard goes.
            self.overhearing = false;
            self.listening += 1;
            self.cancel_mic();
        }
        if new != VoiceModePhase::NeedsScreen {
            self.sent_to = None;
        }
        if new != self.phase {
            self.phase = new;
            self.out.push(VoiceModeAction::Phase { phase: new });
        }
    }

    /// The line went on to something else while what was said was on its way: it is muted, reads,
    /// has the owner at the screen, or hears their next turn. What was said still goes, and leaves it at that.
    fn taken(&self) -> bool {
        match self.phase {
            VoiceModePhase::Muted | VoiceModePhase::Speaking | VoiceModePhase::NeedsScreen => true,
            _ => self.kept.is_some() || self.owner_speaks(),
        }
    }

    /// The owner is saying something, or said it and it waits its turn to go.
    fn owner_speaks(&self) -> bool {
        let hears = match self.phase {
            VoiceModePhase::Listening => true,
            VoiceModePhase::Waiting => self.overhearing,
            _ => false,
        };
        hears && (self.heard || self.due.is_some())
    }

    /// Replies stay on screen where the line is not open; that a note did not go is still told.
    fn drop_replies(&mut self) {
        if !self.options.continuous {
            self.queue.retain(Reading::is_refusal);
        }
    }

    /// A reading that began ended.
    fn read_out(&mut self, reading: &Reading) {
        self.out.push(VoiceModeAction::Read {
            id: reading.id().to_owned(),
            heard: true,
        });
    }

    fn mute(&mut self) {
        self.listening += 1;
        self.cancel_mic();
        if self.phase == VoiceModePhase::Speaking
            && let Some(reading) = self.reading.clone()
        {
            self.queue.push_front(reading);
        }
        self.reading = None;
        self.reading_text = None;
        self.out.push(VoiceModeAction::StopSpeaker);
        self.set(VoiceModePhase::Muted);
        self.listen_muted_in();
    }

    /// What was heard while muted goes.
    fn unmute(&mut self, chat: &dyn VoiceChat) {
        // What has the owner at the screen still does.
        if let Some(wants) = self.wants(chat) {
            return self.take_screen(wants);
        }
        self.listening += 1;
        self.cancel_mic();
        if self.queue.is_empty() {
            self.after_reading(chat);
        } else {
            self.read_next(chat);
        }
    }

    /// A due turn no longer has a microphone: the line says it is on its way, not that it listens.
    fn keep_due(&mut self) {
        let Some(elapsed) = self.due.take_if(|_| self.phase != VoiceModePhase::Muted) else {
            return;
        };
        self.kept = Some(Kept {
            overheard: self.phase == VoiceModePhase::Waiting && self.overhearing,
            short: elapsed <= WORD_SECONDS,
            turn: self.listening,
        });
        self.overhearing = false;
        self.heard = false;
    }

    /// Drops the turn being recorded; one that is kept has no microphone to cancel.
    fn cancel_mic(&mut self) {
        self.due = None;
        if self.kept.is_some() {
            return;
        }
        self.out.push(VoiceModeAction::CancelMic);
    }

    fn speech_began(&mut self) {
        let turn = self.listening;
        self.out.push(VoiceModeAction::SpeechBegan { turn });
    }

    fn start_mic(&mut self, why: Mic) {
        self.due = None;
        self.mic = Some((self.listening, why));
        self.out.push(VoiceModeAction::StartMic {
            attempt: self.listening,
        });
    }

    fn listen(&mut self, chat: &dyn VoiceChat) {
        if self.ended {
            return;
        }
        // An open line reads what waited while the owner spoke.
        if self.options.continuous && !self.queue.is_empty() {
            return self.read_next(chat);
        }
        if self.kept.is_some() {
            return self.set(VoiceModePhase::Sending);
        }
        self.set(VoiceModePhase::Listening);
        self.start_turn(Mic::Listen);
    }

    fn start_turn(&mut self, why: Mic) {
        self.heard = false;
        self.listening += 1;
        self.out.push(VoiceModeAction::WordsBegin { keep: false });
        self.start_mic(why);
    }

    /// The agent works on the turn; with `overhear` the line listens meanwhile.
    fn wait(&mut self) {
        if self.phase == VoiceModePhase::Waiting && self.overhearing {
            return;
        }
        if self.kept.is_some() {
            return self.set(VoiceModePhase::Sending);
        }
        self.set(VoiceModePhase::Waiting);
        if !self.options.overhear || self.ended {
            return;
        }
        self.overhearing = true;
        self.start_turn(Mic::Overhear);
    }

    fn listen_muted_in(&mut self) {
        let deaf = self.ended || self.interrupted || self.kept.is_some();
        if self.phase != VoiceModePhase::Muted || !self.options.listen_muted || deaf {
            return;
        }
        self.listening += 1;
        self.start_mic(Mic::Muted);
    }

    /// After what was said: overheard, the agent goes on working; else the
    /// line listens (`reading`: or waits on a working agent).
    fn resume_after(&mut self, chat: &dyn VoiceChat, overheard: bool, reading: bool) {
        if self.taken() {
            return;
        }
        if overheard {
            self.wait();
        } else if reading {
            self.after_reading(chat);
        } else {
            self.listen(chat);
        }
    }

    fn send(&mut self, elapsed: f64) {
        let overheard = self.phase == VoiceModePhase::Waiting && self.overhearing;
        let hears = matches!(
            self.phase,
            VoiceModePhase::Listening | VoiceModePhase::Muted
        );
        if !hears && !overheard {
            return;
        }
        if self.said.is_some() {
            self.due = Some(elapsed);
            return;
        }
        if self.phase == VoiceModePhase::Muted {
            self.said = Some(Said::FinishingMuted);
            self.out.push(VoiceModeAction::FinishMic { short: false });
            return;
        }
        // Recorded while the agent works: it goes on working, so the turn's clock stays.
        self.overhearing = false;
        let short = elapsed <= WORD_SECONDS;
        self.set(VoiceModePhase::Sending);
        self.said = Some(Said::Finishing {
            overheard,
            short,
            turn: self.listening,
        });
        self.out.push(VoiceModeAction::FinishMic { short });
    }

    /// The turn that ended while the one before was on its way, now that nothing is.
    fn send_due(&mut self) {
        if self.said.is_some() {
            return;
        }
        if let Some(kept) = self.kept.take() {
            let Kept {
                overheard,
                short,
                turn,
            } = kept;
            if !self.taken() {
                self.set(VoiceModePhase::Sending);
            }
            self.said = Some(Said::Finishing {
                overheard,
                short,
                turn,
            });
            self.out.push(VoiceModeAction::FinishMic { short });
        } else if let Some(elapsed) = self.due.take() {
            self.send(elapsed);
        }
    }

    fn post(&mut self, said: Post, overheard: bool) {
        if !self.taken() {
            if self.phase == VoiceModePhase::Listening {
                // Nothing said yet in the turn that began meanwhile: it begins again after this.
                self.listening += 1;
                self.cancel_mic();
            }
            self.set(VoiceModePhase::Sending);
        }
        self.drop_replies();
        self.said = Some(Said::Posting { overheard });
        self.out.push(match said {
            Post::Voice => VoiceModeAction::SendVoice,
            Post::Text(text) => VoiceModeAction::SendText { text },
        });
    }

    fn update_in(&mut self, chat: &dyn VoiceChat) {
        if self.ended {
            return;
        }
        let topic = self.topic.clone();
        let topic = topic.as_deref();
        let agent = self.agent(chat);
        if agent == Some(AgentState::Running) {
            self.turn.saw_running = true;
        }
        let muted = self.phase == VoiceModePhase::Muted;
        let running = agent == Some(AgentState::Running);
        let open = |id: &str| {
            let mut messages = chat.messages(topic).iter();
            messages.any(|m| m.id == id && asks(m))
        };
        if let Some(id) = &self.left {
            self.answered |= !open(id);
            if running || self.answered {
                self.left = None;
            }
        }
        if let Some(id) = &self.asked {
            self.seen_waiting |= !running;
            self.seen_asking |= agent == Some(AgentState::Question);
            if !open(id) {
                self.asked = None;
                self.answered = true;
            } else if match agent {
                // Answered in the terminal, where the agent works on.
                Some(AgentState::Running) => self.seen_waiting,
                Some(AgentState::Exited) => true,
                // Another approval may wait beside it.
                Some(AgentState::Question | AgentState::Approval | AgentState::Unknown) | None => {
                    false
                }
                Some(_) => self.seen_asking,
            } {
                let left = self.asked.take();
                self.left = left.filter(|_| !running && agent != Some(AgentState::Exited));
            }
        }
        let still = matches!(
            self.phase,
            VoiceModePhase::Listening | VoiceModePhase::Sending
        );
        self.answered &= !running || still;
        let wants = self.wants(chat);
        self.wanted = wants.is_some();
        if wants == Some(Wants::Approval) && !muted && !self.at_screen(Wants::Approval) {
            return self.take_screen(Wants::Approval);
        }
        if self.phase == VoiceModePhase::NeedsScreen && wants.is_none() {
            // The microphone never hears the notice.
            self.out.push(VoiceModeAction::StopSpeaker);
            self.after_reading(chat);
        }
        while let Some(note) = self.turn.refused(chat, topic) {
            self.drop_replies();
            let first = |r: &&Reading| r.is_priority() || r.is_refusal();
            let after = self.queue.iter().take_while(first).count();
            let notice = Reading::Notice {
                id: format!("voice-refused-{note}"),
                text: REFUSED_NOTICE.to_owned(),
                kind: Notice::Refusal,
            };
            self.queue.insert(after, notice);
        }
        let mut replies: Vec<(String, bool, bool)> = self
            .turn
            .replies(chat, topic)
            .into_iter()
            .map(|m| (m.id.clone(), m.format == Format::Question, false))
            .collect();
        if self.options.continuous {
            let arrived = self.turn.arrived(chat, topic, self.since).into_iter();
            replies.extend(arrived.map(|m| (m.id.clone(), m.format == Format::Question, true)));
        }
        let mut asked = None;
        for (id, question, unprompted) in replies {
            if question {
                asked = Some(id);
            } else {
                self.queue.push_back(Reading::Reply { id, unprompted });
            }
        }
        if let Some(id) = asked {
            // Its message may come before the agent shows as waiting.
            self.seen_waiting = !running;
            self.seen_asking = agent == Some(AgentState::Question);
            self.answered = false;
            self.left = None;
            self.asked = Some(id.clone());
            self.wanted = true;
            // The agent showed as asking before its card came: said already.
            if let Some((Wants::Answer, card @ None)) = &mut self.sent_to {
                *card = Some(id);
            }
        }
        if self.wants(chat) == Some(Wants::Answer) && !muted && !self.at_screen(Wants::Answer) {
            return self.take_screen(Wants::Answer);
        }
        if muted {
            return;
        }
        if !self.queue.is_empty() {
            // Overheard while the agent works: the owner finishes first.
            if self.phase == VoiceModePhase::Waiting && self.owner_speaks() {
                return;
            }
            match self.phase {
                VoiceModePhase::Waiting | VoiceModePhase::Sending => self.read_next(chat),
                // No microphone: the line still reads, and tries it again after.
                VoiceModePhase::Paused => self.read_next(chat),
                VoiceModePhase::Listening if !self.owner_speaks() => {
                    // A reply that came after the agent went quiet: read before the owner speaks.
                    self.listening += 1;
                    self.cancel_mic();
                    self.read_next(chat);
                }
                VoiceModePhase::Speaking => {}
                // The owner is talking, or the screen has them: the reply stays on screen.
                _ => self.drop_replies(),
            }
            return;
        }
        let listens = self.phase == VoiceModePhase::Listening && !self.owner_speaks();
        if running && self.answered && listens {
            self.answered = false;
            // It works on with the answer: the line waits for it.
            self.listening += 1;
            self.cancel_mic();
            self.wait();
        }
        // The owner speaks while the agent works: what they say goes first.
        if self.phase == VoiceModePhase::Waiting
            && !self.owner_speaks()
            && self.turn.saw_running
            && agent.is_some_and(|a| a != AgentState::Running && a != AgentState::Starting)
        {
            self.listen(chat);
        }
    }

    /// What the agent waits for at the screen: as its state says, whether a card shows it or not,
    /// or a card whose question is open.
    fn wants(&self, chat: &dyn VoiceChat) -> Option<Wants> {
        match self.agent(chat) {
            Some(AgentState::Approval) => Some(Wants::Approval),
            Some(AgentState::Question) => Some(Wants::Answer),
            _ => self.asked.as_ref().map(|_| Wants::Answer),
        }
    }

    /// Whether the owner was sent to the screen for it, and for this question if a card has it.
    fn at_screen(&self, wants: Wants) -> bool {
        let this = |card: &Option<String>| {
            wants == Wants::Approval || self.asked.is_none() || *card == self.asked
        };
        let sent = self.sent_to.as_ref();
        self.phase == VoiceModePhase::NeedsScreen
            && sent.is_some_and(|(to, card)| *to == wants && this(card))
    }

    fn take_screen(&mut self, wants: Wants) {
        let (id, text) = match (wants, &self.asked) {
            (Wants::Approval, _) => ("voice-approval", APPROVAL_NOTICE),
            (Wants::Answer, Some(card)) => (card.as_str(), QUESTION_NOTICE),
            (Wants::Answer, None) => ("voice-question", QUESTION_NOTICE),
        };
        let id = id.to_owned();
        self.sent_to = Some((wants, self.asked.clone()));
        // An open line reads what waited, and what this cuts off, once the owner is back.
        if let Some(reading) = self.reading.take() {
            self.queue.push_front(reading);
        }
        self.reading_text = None;
        self.drop_replies();
        self.cancel_mic();
        self.listening += 1;
        self.set(VoiceModePhase::NeedsScreen);
        self.out.push(VoiceModeAction::Speak {
            id: id.clone(),
            topic: self.topic.clone(),
            text: text.to_owned(),
            server: text.to_owned(),
        });
        self.read.push(id);
    }

    fn read_next(&mut self, chat: &dyn VoiceChat) {
        while let Some(next) = self.queue.pop_front() {
            let (speak, tone) = match &next {
                Reading::Reply { id, unprompted } => {
                    let Some(message) = chat
                        .messages(self.topic.as_deref())
                        .iter()
                        .find(|m| &m.id == id)
                    else {
                        continue;
                    };
                    let spoken = chat.spoken(message);
                    let (text, server) = if self.options.narrows {
                        let markdown = crate::command::markdown_of(message);
                        let text = crate::command::without_agent_lines(&markdown, &spoken, None);
                        (text.clone(), text)
                    } else {
                        (spoken, narration_text(message))
                    };
                    let speak = VoiceModeAction::Speak {
                        id: id.clone(),
                        topic: message.topic.clone(),
                        text,
                        server,
                    };
                    (speak, *unprompted)
                }
                Reading::Notice { id, text, kind } => {
                    let speak = VoiceModeAction::Speak {
                        id: id.clone(),
                        topic: self.topic.clone(),
                        text: text.clone(),
                        server: text.clone(),
                    };
                    (speak, *kind == Notice::Priority)
                }
            };
            let VoiceModeAction::Speak { text, .. } = &speak else {
                unreachable!()
            };
            if text.trim().is_empty() {
                continue;
            }
            self.reading_text = Some(text.clone());
            self.reading = Some(next.clone());
            self.last = Some(next);
            self.set(VoiceModePhase::Speaking);
            self.listening += 1;
            let attempt = self.listening;
            if tone && self.options.earcon {
                // The owner may speak over the tone, as over the reading: "skip" then cancels what was about to be read.
                if self.options.barge_in {
                    self.out.push(VoiceModeAction::Monitor { on: true });
                }
                self.after_tone = Some((attempt, speak));
                self.out.push(VoiceModeAction::Tone { attempt });
            } else {
                self.say_now(attempt, speak);
            }
            return;
        }
        self.reading = None;
        self.reading_text = None;
        self.after_reading(chat);
    }

    fn say_now(&mut self, attempt: u32, speak: VoiceModeAction) {
        if self.ended || attempt != self.listening || self.phase != VoiceModePhase::Speaking {
            return;
        }
        if let VoiceModeAction::Speak { id, .. } = &speak {
            self.read.push(id.clone());
        }
        self.out.push(speak);
        if self.options.barge_in {
            self.out.push(VoiceModeAction::Monitor { on: true });
        }
    }

    fn spoke_in(&mut self, chat: &dyn VoiceChat) {
        if self.phase != VoiceModePhase::Speaking {
            return;
        }
        let done = self.reading.take();
        self.reading_text = None;
        if let Some(done) = done {
            self.read_out(&done);
        }
        if self.queue.is_empty() {
            self.after_reading(chat);
        } else {
            self.read_next(chat);
        }
    }

    fn after_reading(&mut self, chat: &dyn VoiceChat) {
        if self.agent(chat) == Some(AgentState::Running) {
            self.wait();
        } else {
            self.listen(chat);
        }
    }
}

#[cfg(test)]
#[path = "mode_tests.rs"]
mod tests;
