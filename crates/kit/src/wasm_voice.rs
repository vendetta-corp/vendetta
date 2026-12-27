//! The web client's bindings for voice (`voice`): voice mode, the read-aloud
//! timeline, voice calls and their nudges, the level detector, and voice
//! notes. Structured values go out as JSON text; times are seconds.
use crate::chat::Chat;
use crate::voice::{call, level, mode, notes, read};
use crate::wasm_chat::WebChatEngine;
use wasm_bindgen::prelude::*;

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Voice mode's decisions; each call answers with the actions to do, in order, as JSON.
#[wasm_bindgen(js_name = VoiceModeEngine)]
pub struct WebVoiceMode {
    mode: mode::VoiceMode,
}

#[wasm_bindgen(js_class = VoiceModeEngine)]
impl WebVoiceMode {
    /// `options`: `VoiceModeOptions` as JSON.
    #[wasm_bindgen(constructor)]
    pub fn new(topic: Option<String>, options: &str) -> WebVoiceMode {
        let options = serde_json::from_str(options).unwrap_or_default();
        WebVoiceMode {
            mode: mode::VoiceMode::new(topic, options),
        }
    }

    fn with(
        &mut self,
        chat: &WebChatEngine,
        call: impl FnOnce(&mut mode::VoiceMode, &Chat) -> Vec<mode::VoiceModeAction>,
    ) -> String {
        json(&call(&mut self.mode, &chat.chat))
    }

    pub fn view(&self) -> String {
        json(&self.mode.view())
    }

    /// The last note's client ID.
    pub fn note(&self) -> Option<String> {
        self.mode.note().map(str::to_owned)
    }

    pub fn start(&mut self, chat: &WebChatEngine, now_ms: f64) -> String {
        self.with(chat, |m, r| m.start(r, now_ms))
    }

    pub fn end(&mut self) -> String {
        json(&self.mode.end())
    }

    #[wasm_bindgen(js_name = micStarted)]
    pub fn mic_started(&mut self, attempt: u32, ok: bool, recognizes: bool) -> String {
        json(&self.mode.mic_started(attempt, ok, recognizes))
    }

    #[wasm_bindgen(js_name = micLost)]
    pub fn mic_lost(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.mic_lost(r))
    }

    pub fn heard(&mut self) -> String {
        json(&self.mode.heard())
    }

    #[wasm_bindgen(js_name = inputEnded)]
    pub fn input_ended(&mut self, elapsed: f64) -> String {
        json(&self.mode.input_ended(elapsed))
    }

    #[wasm_bindgen(js_name = sendNow)]
    pub fn send_now(&mut self, elapsed: f64) -> String {
        json(&self.mode.send_now(elapsed))
    }

    pub fn finished(&mut self, chat: &WebChatEngine, note: bool, words: Option<String>) -> String {
        self.with(chat, |m, r| m.finished(r, note, words))
    }

    pub fn transcribed(&mut self, text: Option<String>) -> String {
        json(&self.mode.transcribed(text))
    }

    pub fn intercepted(&mut self, chat: &WebChatEngine, handled: bool) -> String {
        self.with(chat, |m, r| m.intercepted(r, handled))
    }

    pub fn posted(
        &mut self,
        chat: &WebChatEngine,
        client_id: Option<String>,
        now_ms: f64,
    ) -> String {
        self.with(chat, |m, r| m.posted(r, client_id, now_ms))
    }

    #[wasm_bindgen(js_name = toneDone)]
    pub fn tone_done(&mut self, attempt: u32) -> String {
        json(&self.mode.tone_done(attempt))
    }

    pub fn spoke(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.spoke(r))
    }

    #[wasm_bindgen(js_name = bargedIn)]
    pub fn barged_in(&mut self) -> String {
        json(&self.mode.barged_in())
    }

    #[wasm_bindgen(js_name = setMuted)]
    pub fn set_muted(&mut self, chat: &WebChatEngine, on: bool) -> String {
        self.with(chat, |m, r| m.set_muted(r, on))
    }

    #[wasm_bindgen(js_name = listenMuted)]
    pub fn listen_muted(&mut self) -> String {
        json(&self.mode.listen_muted())
    }

    pub fn repeat(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.repeat(r))
    }

    pub fn announce(&mut self, chat: &WebChatEngine, id: String, text: String) -> String {
        self.with(chat, |m, r| m.announce(r, id, text))
    }

    pub fn say(&mut self, chat: &WebChatEngine, id: String, text: String) -> String {
        self.with(chat, |m, r| m.say(r, id, text))
    }

    pub fn skip(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.skip(r))
    }

    #[wasm_bindgen(js_name = stopReading)]
    pub fn stop_reading(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.stop_reading(r))
    }

    pub fn update(&mut self, chat: &WebChatEngine) -> String {
        self.with(chat, |m, r| m.update(r))
    }
}

/// What the server reads of a held message (`read::narration_text`); empty when it is not held.
#[wasm_bindgen(js_name = narrationText)]
pub fn narration_text(chat: &WebChatEngine, topic: Option<String>, id: &str) -> String {
    chat.chat
        .shown(topic.as_deref(), id)
        .as_ref()
        .map(read::narration_text)
        .unwrap_or_default()
}

/// The server's reading as its pieces arrive; steps and positions as JSON.
#[wasm_bindgen]
pub struct ReadTimeline(read::ReadTimeline);

#[wasm_bindgen]
impl ReadTimeline {
    #[wasm_bindgen(constructor)]
    pub fn new() -> ReadTimeline {
        ReadTimeline(read::ReadTimeline::new())
    }

    pub fn count(&self) -> u32 {
        self.0.count()
    }

    pub fn piece(&self) -> Option<u32> {
        self.0.piece()
    }

    pub fn waiting(&self) -> bool {
        self.0.waiting()
    }

    pub fn received(&mut self, duration: Option<f64>, estimate: Option<f64>) -> String {
        json(&self.0.received(duration, estimate))
    }

    pub fn measured(&mut self, piece: u32, duration: f64) {
        self.0.measured(piece, duration)
    }

    pub fn done(&mut self) -> String {
        json(&self.0.done())
    }

    pub fn ended(&mut self, piece: u32) -> String {
        json(&self.0.ended(piece))
    }

    pub fn position(&self, current: f64) -> String {
        json(&self.0.position(current))
    }

    pub fn seek(&mut self, seconds: f64) -> String {
        json(&self.0.seek(seconds))
    }

    pub fn skip(&mut self, delta: f64, current: f64) -> String {
        json(&self.0.skip(delta, current))
    }

    #[wasm_bindgen(js_name = seekFraction)]
    pub fn seek_fraction(&mut self, fraction: f64, current: f64) -> String {
        json(&self.0.seek_fraction(fraction, current))
    }
}

impl Default for ReadTimeline {
    fn default() -> Self {
        Self::new()
    }
}

/// A frame's level for the orb: 0 at -50 dB, 1 at 0 dB.
#[wasm_bindgen(js_name = frameLevel)]
pub fn frame_level(samples: &[f32]) -> f32 {
    level::frame_level(samples)
}

/// A turn judged by the level alone; `feed` answers `heard`, `end`, `restart`, or none.
#[wasm_bindgen(js_name = LevelTurn)]
pub struct WebLevelTurn(level::LevelTurn);

#[wasm_bindgen(js_class = LevelTurn)]
impl WebLevelTurn {
    #[wasm_bindgen(constructor)]
    pub fn new(limit: f64) -> WebLevelTurn {
        WebLevelTurn(level::LevelTurn::new(limit))
    }

    pub fn feed(&mut self, level: f32, time: f64) -> Option<String> {
        self.0
            .feed(level, time)
            .map(|e| crate::exports::name_of(&e))
    }

    pub fn elapsed(&self, time: f64) -> f64 {
        self.0.elapsed(time)
    }

    /// It ended, and nothing was said since.
    pub fn ended(&self) -> bool {
        self.0.ended()
    }
}

/// Whether the owner speaks during a call.
#[wasm_bindgen(js_name = OwnerSpeech)]
pub struct WebOwnerSpeech(level::OwnerSpeech);

#[wasm_bindgen(js_class = OwnerSpeech)]
impl WebOwnerSpeech {
    #[wasm_bindgen(constructor)]
    pub fn new(hold: Option<f64>) -> WebOwnerSpeech {
        WebOwnerSpeech(level::OwnerSpeech::new(hold))
    }

    pub fn vad(&mut self, score: f64, now: f64) {
        self.0.vad(score, now)
    }

    pub fn level(&mut self, level: f32, now: f64) {
        self.0.level(level, now)
    }

    pub fn speaking(&self, now: f64) -> bool {
        self.0.speaking(now)
    }
}

/// A voice call's session; each call answers with the actions to do, in order, as JSON.
#[wasm_bindgen(js_name = VoiceCallSession)]
pub struct WebVoiceCall(call::VoiceCallSession);

#[wasm_bindgen(js_class = VoiceCallSession)]
impl WebVoiceCall {
    #[wasm_bindgen(constructor)]
    pub fn new(topic: Option<String>, transports: Vec<String>) -> WebVoiceCall {
        WebVoiceCall(call::VoiceCallSession::new(topic, transports))
    }

    pub fn view(&self) -> String {
        json(&self.0.view())
    }

    pub fn start(&mut self) -> String {
        json(&self.0.start())
    }

    pub fn started(&mut self, reply: Option<String>, failure: Option<String>) -> String {
        json(&self.0.started(reply, failure))
    }

    pub fn opened(&mut self, ok: bool) -> String {
        json(&self.0.opened(ok))
    }

    pub fn voice(&mut self, event: &str) -> String {
        json(&self.0.voice(event))
    }

    pub fn provider(&mut self, session: &str, event: &str) -> String {
        json(&self.0.provider(session, event))
    }

    pub fn speaking(&mut self, on: bool) -> String {
        json(&self.0.speaking(on))
    }

    pub fn interrupted(&mut self) -> String {
        json(&self.0.interrupted())
    }

    pub fn transcript(&mut self, owner: bool, text: String) -> String {
        json(&self.0.transcript(owner, text))
    }

    pub fn closed(&mut self) -> String {
        json(&self.0.closed())
    }

    #[wasm_bindgen(js_name = closeGrace)]
    pub fn close_grace(&mut self) -> String {
        json(&self.0.close_grace())
    }

    pub fn failed(&mut self, message: String) -> String {
        json(&self.0.failed(message))
    }

    #[wasm_bindgen(js_name = sendProvider)]
    pub fn send_provider(&mut self, event: &str) -> String {
        json(&self.0.send_provider(event))
    }

    pub fn tick(&mut self, input: f32, output: f32, speaking: bool) -> String {
        json(&self.0.tick(input, output, speaking))
    }

    pub fn focus(&mut self, topic: Option<String>) -> String {
        json(&self.0.focus(topic))
    }

    #[wasm_bindgen(js_name = setMuted)]
    pub fn set_muted(&mut self, on: bool) -> String {
        json(&self.0.set_muted(on))
    }

    pub fn stop(&mut self) -> String {
        json(&self.0.stop())
    }

    pub fn dropped(&mut self) -> String {
        json(&self.0.dropped())
    }
}

/// The `elevenlabs-websocket` transport's nudges.
#[wasm_bindgen(js_name = VoiceNudges)]
pub struct WebNudges(call::VoiceNudges);

#[wasm_bindgen(js_class = VoiceNudges)]
impl WebNudges {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WebNudges {
        WebNudges(call::VoiceNudges::new())
    }

    pub fn held(&self) -> u32 {
        self.0.held()
    }

    pub fn nudged(&self) -> Vec<String> {
        self.0.nudged.clone()
    }

    pub fn event(&mut self, event: &str, now: f64) {
        self.0.event(event, now)
    }

    pub fn playing(&mut self, on: bool) {
        self.0.playing(on)
    }

    pub fn interrupted(&mut self) {
        self.0.interrupted()
    }

    pub fn transcript(&mut self, owner: bool, text: &str, now: f64) -> bool {
        self.0.transcript(owner, text, now)
    }

    /// `VoiceNudgeTick` as JSON.
    pub fn tick(
        &mut self,
        now: f64,
        playing: bool,
        hearing: bool,
        thinking: bool,
        ready: bool,
    ) -> String {
        json(&self.0.tick(now, playing, hearing, thinking, ready))
    }

    pub fn clear(&mut self) {
        self.0.clear()
    }
}

impl Default for WebNudges {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen(js_name = nudgeText)]
pub fn nudge_text(nonce: &str) -> String {
    call::nudge_text(nonce)
}

/// The limit a recording takes: the server's last word, else the standard.
#[wasm_bindgen(js_name = voiceLimit)]
pub fn voice_limit(server: Option<f64>) -> u32 {
    notes::limit(server)
}

#[wasm_bindgen(js_name = voiceTimeLeft)]
pub fn voice_time_left(elapsed: f64, limit: f64) -> Option<u32> {
    notes::time_left(elapsed, limit)
}

#[wasm_bindgen(js_name = voiceLeftLabel)]
pub fn voice_left_label(seconds: u32) -> String {
    notes::left_label(seconds)
}

/// Which kept notes go, from `[{id, at_ms}]` as JSON.
#[wasm_bindgen(js_name = keptVoiceExpired)]
pub fn kept_voice_expired(notes: &str, now_ms: f64) -> Vec<String> {
    let notes: Vec<notes::KeptVoiceNote> = serde_json::from_str(notes).unwrap_or_default();
    notes::expired(&notes, now_ms as i64)
}

/// Voice's times in seconds, as JSON: `{closeGrace, tick, vadHold, nudgeQuiet, nudgeMaxAge, nudgeAnswer, longestTurn}`.
#[wasm_bindgen(js_name = voiceConstants)]
pub fn voice_constants() -> String {
    serde_json::json!({
        "closeGrace": call::CLOSE_GRACE, "tick": call::TICK, "vadHold": level::VAD_HOLD,
        "nudgeQuiet": call::NUDGE_QUIET, "nudgeMaxAge": call::NUDGE_MAX_AGE, "nudgeAnswer": call::NUDGE_ANSWER,
        "longestTurn": level::LONGEST_TURN,
    })
    .to_string()
}
