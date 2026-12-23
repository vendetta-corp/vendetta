//! The iOS kit's bindings for voice (`voice`), through UniFFI: voice mode,
//! the read-aloud timeline, voice calls and their nudges, the level detector,
//! and voice notes. Each object guards its state with a lock; the app calls
//! them from the main actor.
use crate::chat::Chat;
use crate::ffi_chat::ChatEngine;
use crate::voice::call::{VoiceCallAction, VoiceCallScreen, VoiceNudgeTick};
use crate::voice::mode::{VoiceModeAction, VoiceModeOptions, VoiceModeView};
use crate::voice::read::{ReadPosition, ReadStep};
use crate::voice::{call, level, mode, notes, read};
use std::sync::{Arc, Mutex, MutexGuard};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Voice mode's decisions; each call answers with the actions to do, in order.
#[derive(uniffi::Object)]
pub struct VoiceModeEngine {
    mode: Mutex<mode::VoiceMode>,
}

impl VoiceModeEngine {
    fn read(
        &self,
        chat: &ChatEngine,
        call: impl FnOnce(&mut mode::VoiceMode, &Chat) -> Vec<VoiceModeAction>,
    ) -> Vec<VoiceModeAction> {
        let mut mode = lock(&self.mode);
        chat.with(|chat| call(&mut mode, chat))
    }

    fn own(
        &self,
        call: impl FnOnce(&mut mode::VoiceMode) -> Vec<VoiceModeAction>,
    ) -> Vec<VoiceModeAction> {
        call(&mut lock(&self.mode))
    }
}

#[uniffi::export]
impl VoiceModeEngine {
    #[uniffi::constructor]
    pub fn new(topic: Option<String>, options: VoiceModeOptions) -> Arc<Self> {
        Arc::new(VoiceModeEngine {
            mode: Mutex::new(mode::VoiceMode::new(topic, options)),
        })
    }

    pub fn view(&self) -> VoiceModeView {
        lock(&self.mode).view()
    }

    /// The last note's client ID.
    pub fn note(&self) -> Option<String> {
        lock(&self.mode).note().map(str::to_owned)
    }

    pub fn start(&self, chat: &ChatEngine, now_ms: f64) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.start(r, now_ms))
    }

    pub fn end(&self) -> Vec<VoiceModeAction> {
        self.own(|m| m.end())
    }

    pub fn mic_started(&self, attempt: u32, ok: bool, recognizes: bool) -> Vec<VoiceModeAction> {
        self.own(|m| m.mic_started(attempt, ok, recognizes))
    }

    pub fn mic_lost(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.mic_lost(r))
    }

    pub fn voice_lost(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.voice_lost(r))
    }

    pub fn interrupted(&self, chat: &ChatEngine, on: bool) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.interrupted(r, on))
    }

    pub fn heard(&self) -> Vec<VoiceModeAction> {
        self.own(|m| m.heard())
    }

    pub fn input_ended(&self, elapsed: f64) -> Vec<VoiceModeAction> {
        self.own(|m| m.input_ended(elapsed))
    }

    pub fn send_now(&self, elapsed: f64) -> Vec<VoiceModeAction> {
        self.own(|m| m.send_now(elapsed))
    }

    pub fn finished(
        &self,
        chat: &ChatEngine,
        note: bool,
        words: Option<String>,
    ) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.finished(r, note, words))
    }

    pub fn transcribed(&self, text: Option<String>) -> Vec<VoiceModeAction> {
        self.own(|m| m.transcribed(text))
    }

    pub fn intercepted(&self, chat: &ChatEngine, handled: bool) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.intercepted(r, handled))
    }

    pub fn posted(
        &self,
        chat: &ChatEngine,
        client_id: Option<String>,
        now_ms: f64,
    ) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.posted(r, client_id, now_ms))
    }

    pub fn tone_done(&self, attempt: u32) -> Vec<VoiceModeAction> {
        self.own(|m| m.tone_done(attempt))
    }

    pub fn spoke(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.spoke(r))
    }

    pub fn barged_in(&self) -> Vec<VoiceModeAction> {
        self.own(|m| m.barged_in())
    }

    pub fn set_muted(&self, chat: &ChatEngine, on: bool) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.set_muted(r, on))
    }

    pub fn listen_muted(&self) -> Vec<VoiceModeAction> {
        self.own(|m| m.listen_muted())
    }

    pub fn repeat(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.repeat(r))
    }

    pub fn announce(&self, chat: &ChatEngine, id: String, text: String) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.announce(r, id, text))
    }

    pub fn say(&self, chat: &ChatEngine, id: String, text: String) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.say(r, id, text))
    }

    pub fn skip(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.skip(r))
    }

    pub fn stop_reading(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.stop_reading(r))
    }

    pub fn update(&self, chat: &ChatEngine) -> Vec<VoiceModeAction> {
        self.read(chat, |m, r| m.update(r))
    }
}

#[uniffi::export]
impl ChatEngine {
    /// What the server reads of a held message (`read::narration_text`); empty when it is not held.
    pub fn narration_text(&self, topic: Option<String>, id: String) -> String {
        self.with(|chat| {
            chat.find(topic.as_deref(), &id)
                .map(read::narration_text)
                .unwrap_or_default()
        })
    }
}

/// The server's reading as its pieces arrive.
#[derive(uniffi::Object)]
pub struct ReadTimeline(Mutex<read::ReadTimeline>);

#[uniffi::export]
impl ReadTimeline {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(ReadTimeline(Mutex::new(read::ReadTimeline::new())))
    }

    pub fn count(&self) -> u32 {
        lock(&self.0).count()
    }

    pub fn piece(&self) -> Option<u32> {
        lock(&self.0).piece()
    }

    pub fn waiting(&self) -> bool {
        lock(&self.0).waiting()
    }

    pub fn received(&self, duration: Option<f64>, estimate: Option<f64>) -> ReadStep {
        lock(&self.0).received(duration, estimate)
    }

    pub fn measured(&self, piece: u32, duration: f64) {
        lock(&self.0).measured(piece, duration)
    }

    pub fn done(&self) -> ReadStep {
        lock(&self.0).done()
    }

    pub fn ended(&self, piece: u32) -> ReadStep {
        lock(&self.0).ended(piece)
    }

    pub fn position(&self, current: f64) -> ReadPosition {
        lock(&self.0).position(current)
    }

    pub fn seek(&self, seconds: f64) -> ReadStep {
        lock(&self.0).seek(seconds)
    }

    pub fn skip(&self, delta: f64, current: f64) -> ReadStep {
        lock(&self.0).skip(delta, current)
    }

    pub fn seek_fraction(&self, fraction: f64, current: f64) -> ReadStep {
        lock(&self.0).seek_fraction(fraction, current)
    }
}

/// The microphone level against the room's own.
#[derive(uniffi::Object)]
pub struct LevelGate(Mutex<level::LevelGate>);

#[uniffi::export]
impl LevelGate {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(LevelGate(Mutex::new(level::LevelGate::default())))
    }

    pub fn feed(&self, level: f32, time: f64) -> Option<level::LevelGateEvent> {
        lock(&self.0).feed(level, time)
    }

    pub fn heard_at(&self) -> Option<f64> {
        lock(&self.0).heard_at
    }

    /// It ended, and nothing was said since.
    pub fn paused(&self) -> bool {
        lock(&self.0).paused
    }
}

/// A turn judged by the level alone.
#[derive(uniffi::Object)]
pub struct LevelTurn(Mutex<level::LevelTurn>);

#[uniffi::export]
impl LevelTurn {
    #[uniffi::constructor]
    pub fn new(limit: f64) -> Arc<Self> {
        Arc::new(LevelTurn(Mutex::new(level::LevelTurn::new(limit))))
    }

    pub fn feed(&self, level: f32, time: f64) -> Option<level::LevelTurnEvent> {
        lock(&self.0).feed(level, time)
    }

    pub fn elapsed(&self, time: f64) -> f64 {
        lock(&self.0).elapsed(time)
    }

    /// It ended, and nothing was said since.
    pub fn ended(&self) -> bool {
        lock(&self.0).ended()
    }
}

/// Whether the owner speaks during a call.
#[derive(uniffi::Object)]
pub struct OwnerSpeech(Mutex<level::OwnerSpeech>);

#[uniffi::export]
impl OwnerSpeech {
    #[uniffi::constructor]
    pub fn new(hold: Option<f64>) -> Arc<Self> {
        Arc::new(OwnerSpeech(Mutex::new(level::OwnerSpeech::new(hold))))
    }

    pub fn vad(&self, score: f64, now: f64) {
        lock(&self.0).vad(score, now)
    }

    pub fn level(&self, level: f32, now: f64) {
        lock(&self.0).level(level, now)
    }

    pub fn speaking(&self, now: f64) -> bool {
        lock(&self.0).speaking(now)
    }
}

/// The level for the orb from a buffer's RMS.
#[uniffi::export]
pub fn mic_level(rms: f32) -> f32 {
    level::mic_level(rms)
}

/// A voice call's session; each call answers with the actions to do, in order.
#[derive(uniffi::Object)]
pub struct VoiceCallSession(Mutex<call::VoiceCallSession>);

#[uniffi::export]
impl VoiceCallSession {
    #[uniffi::constructor]
    pub fn new(topic: Option<String>, transports: Vec<String>) -> Arc<Self> {
        Arc::new(VoiceCallSession(Mutex::new(call::VoiceCallSession::new(
            topic, transports,
        ))))
    }

    pub fn view(&self) -> VoiceCallScreen {
        lock(&self.0).view()
    }

    pub fn start(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).start()
    }

    pub fn started(&self, reply: Option<String>, failure: Option<String>) -> Vec<VoiceCallAction> {
        lock(&self.0).started(reply, failure)
    }

    pub fn opened(&self, ok: bool) -> Vec<VoiceCallAction> {
        lock(&self.0).opened(ok)
    }

    pub fn voice(&self, event: String) -> Vec<VoiceCallAction> {
        lock(&self.0).voice(&event)
    }

    pub fn provider(&self, session: String, event: String) -> Vec<VoiceCallAction> {
        lock(&self.0).provider(&session, &event)
    }

    pub fn speaking(&self, on: bool) -> Vec<VoiceCallAction> {
        lock(&self.0).speaking(on)
    }

    pub fn interrupted(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).interrupted()
    }

    pub fn transcript(&self, owner: bool, text: String) -> Vec<VoiceCallAction> {
        lock(&self.0).transcript(owner, text)
    }

    pub fn closed(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).closed()
    }

    pub fn close_grace(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).close_grace()
    }

    pub fn failed(&self, message: String) -> Vec<VoiceCallAction> {
        lock(&self.0).failed(message)
    }

    pub fn send_provider(&self, event: String) -> Vec<VoiceCallAction> {
        lock(&self.0).send_provider(&event)
    }

    pub fn tick(&self, input: f32, output: f32, speaking: bool) -> Vec<VoiceCallAction> {
        lock(&self.0).tick(input, output, speaking)
    }

    pub fn focus(&self, topic: Option<String>) -> Vec<VoiceCallAction> {
        lock(&self.0).focus(topic)
    }

    pub fn set_muted(&self, on: bool) -> Vec<VoiceCallAction> {
        lock(&self.0).set_muted(on)
    }

    pub fn stop(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).stop()
    }

    pub fn dropped(&self) -> Vec<VoiceCallAction> {
        lock(&self.0).dropped()
    }
}

/// The `elevenlabs-websocket` transport's nudges.
#[derive(uniffi::Object)]
pub struct VoiceNudges(Mutex<call::VoiceNudges>);

#[uniffi::export]
impl VoiceNudges {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(VoiceNudges(Mutex::new(call::VoiceNudges::new())))
    }

    pub fn held(&self) -> u32 {
        lock(&self.0).held()
    }

    pub fn nudged(&self) -> Vec<String> {
        lock(&self.0).nudged.clone()
    }

    pub fn event(&self, event: String, now: f64) {
        lock(&self.0).event(&event, now)
    }

    pub fn playing(&self, on: bool) {
        lock(&self.0).playing(on)
    }

    pub fn interrupted(&self) {
        lock(&self.0).interrupted()
    }

    pub fn transcript(&self, owner: bool, text: String, now: f64) -> bool {
        lock(&self.0).transcript(owner, &text, now)
    }

    pub fn tick(
        &self,
        now: f64,
        playing: bool,
        hearing: bool,
        thinking: bool,
        ready: bool,
    ) -> VoiceNudgeTick {
        lock(&self.0).tick(now, playing, hearing, thinking, ready)
    }

    pub fn clear(&self) {
        lock(&self.0).clear()
    }
}

#[uniffi::export]
pub fn nudge_text(nonce: String) -> String {
    call::nudge_text(&nonce)
}

/// What ending a call this way says; none for an ending the owner chose or heard.
#[uniffi::export]
pub fn voice_call_ending(reason: String) -> Option<String> {
    call::ending_text(&reason).map(str::to_owned)
}

#[uniffi::export]
pub fn voice_limit(server: Option<f64>) -> u32 {
    notes::limit(server)
}

#[uniffi::export]
pub fn voice_time_left(elapsed: f64, limit: f64) -> Option<u32> {
    notes::time_left(elapsed, limit)
}

#[uniffi::export]
pub fn voice_left_label(seconds: u32) -> String {
    notes::left_label(seconds)
}

#[uniffi::export]
pub fn kept_voice_expired(notes: Vec<notes::KeptVoiceNote>, now_ms: i64) -> Vec<String> {
    notes::expired(&notes, now_ms)
}

/// A voice mode turn this long, in seconds, sends even without a pause.
#[uniffi::export]
pub fn voice_longest_turn() -> f64 {
    level::LONGEST_TURN
}

/// Voice's times, in seconds.
#[derive(uniffi::Record)]
pub struct KitVoiceConstants {
    /// When a call's transport closes, how long its server's reason may take to follow.
    pub close_grace: f64,
    /// How often a call ticks.
    pub tick: f64,
    pub vad_hold: f64,
    pub nudge_quiet: f64,
    pub nudge_max_age: f64,
    pub nudge_answer: f64,
    pub longest_turn: f64,
}

#[uniffi::export]
pub fn voice_constants() -> KitVoiceConstants {
    KitVoiceConstants {
        close_grace: call::CLOSE_GRACE,
        tick: call::TICK,
        vad_hold: level::VAD_HOLD,
        nudge_quiet: call::NUDGE_QUIET,
        nudge_max_age: call::NUDGE_MAX_AGE,
        nudge_answer: call::NUDGE_ANSWER,
        longest_turn: level::LONGEST_TURN,
    }
}
