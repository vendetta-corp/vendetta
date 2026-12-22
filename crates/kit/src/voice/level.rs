//! Hearing the owner by the microphone's level, where nothing recognizes
//! words: the level against the room's own (`LevelGate`), a level-judged
//! turn's clock (`LevelTurn`), and whether the owner speaks during a call
//! (`OwnerSpeech`). Times are seconds. Cases: `fixtures/kit/voice_level.json`.
use serde::{Deserialize, Serialize};

/// Levels are 0 at -50 dB and 1 at 0 dB, so 0.1 is 5 dB.
pub const SPEECH_MARGIN: f32 = 0.2;
pub const SILENCE_MARGIN: f32 = 0.1;
/// Quiet this long ends what was said.
pub const END_SILENCE: f64 = 1.4;
/// A level this high or more, held this long, is speech.
const SPEECH_FLOOR: f32 = 0.3;
const SPEECH_HOLD: f64 = 0.25;
/// A turn this long sends even without a pause.
pub const LONGEST_TURN: f64 = 90.0;
/// Nobody spoke this long: a level-judged turn starts over, so it never grows large.
pub const IDLE_RESTART: f64 = 60.0;
/// A voice activity score this high is the owner speaking, for `VAD_HOLD` after it.
pub const VAD_ON: f64 = 0.5;
pub const VAD_HOLD: f64 = 0.4;

/// The level for the orb from a buffer's RMS: 0 at -50 dB, 1 at 0 dB.
pub fn mic_level(rms: f32) -> f32 {
    if rms <= 0.0 {
        return 0.0;
    }
    ((20.0 * rms.log10() + 50.0) / 50.0).clamp(0.0, 1.0)
}

/// The level of a frame of samples.
pub fn frame_level(samples: &[f32]) -> f32 {
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    mic_level((sum / samples.len().max(1) as f32).sqrt())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LevelGateEvent {
    Heard,
    Ended,
}

/// The microphone level against the room's own, learned while nobody
/// speaks (phones apply gain control, so fixed levels miss both): speech
/// starts when the level stays up, and ends after a quiet stretch.
#[derive(Clone, Debug, Default)]
pub struct LevelGate {
    floor: Option<f32>,
    loud_since: Option<f64>,
    quiet_since: Option<f64>,
    pub heard_at: Option<f64>,
    /// It ended, and hears speech that goes on as `Heard` again.
    pub paused: bool,
}

impl LevelGate {
    pub fn feed(&mut self, level: f32, time: f64) -> Option<LevelGateEvent> {
        let Some(floor) = self.floor else {
            self.floor = Some(level);
            return None;
        };
        if self.heard_at.is_none() || self.paused {
            if level > (floor + SPEECH_MARGIN).max(SPEECH_FLOOR) {
                let since = *self.loud_since.get_or_insert(time);
                if time - since > SPEECH_HOLD {
                    self.heard_at.get_or_insert(time);
                    self.paused = false;
                    self.quiet_since = None;
                    self.loud_since = None;
                    return Some(LevelGateEvent::Heard);
                }
            } else {
                self.loud_since = None;
                // Follow the room slowly; brief noises barely move it.
                self.floor = Some(if level < floor {
                    floor * 0.7 + level * 0.3
                } else {
                    floor * 0.97 + level * 0.03
                });
            }
            return None;
        }
        if level < floor + SILENCE_MARGIN {
            let since = *self.quiet_since.get_or_insert(time);
            if time - since > END_SILENCE {
                self.paused = true;
                return Some(LevelGateEvent::Ended);
            }
        } else {
            self.quiet_since = None;
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LevelTurnEvent {
    /// Speech began.
    Heard,
    /// The owner stopped speaking, or the turn reached its longest or the limit.
    End,
    /// Nobody spoke for a long while: the recording starts over.
    Restart,
}

/// A turn judged by the level alone: a voice note recorded as outside voice
/// mode, ended by a pause, its longest, or the note's limit.
#[derive(Clone, Debug)]
pub struct LevelTurn {
    gate: LevelGate,
    limit: f64,
    /// It reached its longest or the limit, and said so.
    full: bool,
}

impl LevelTurn {
    /// `limit`: the most one voice note carries, in seconds.
    pub fn new(limit: f64) -> Self {
        LevelTurn {
            gate: LevelGate::default(),
            limit,
            full: false,
        }
    }

    /// The level at `time`, seconds since the turn began. A turn still fed after its end hears
    /// speech that goes on as `Heard` again, and ends again.
    pub fn feed(&mut self, level: f32, time: f64) -> Option<LevelTurnEvent> {
        let event = self.gate.feed(level, time);
        if event == Some(LevelGateEvent::Ended) {
            return Some(LevelTurnEvent::End);
        }
        match self.gate.heard_at {
            Some(_) if self.full || self.gate.paused => None,
            Some(heard) if time - heard > LONGEST_TURN || time >= self.limit => {
                self.full = true;
                Some(LevelTurnEvent::End)
            }
            Some(_) => event.map(|_| LevelTurnEvent::Heard),
            None if time > IDLE_RESTART.min(self.limit) => Some(LevelTurnEvent::Restart),
            None => None,
        }
    }

    /// Seconds of speech at `time`: since it began, none before.
    pub fn elapsed(&self, time: f64) -> f64 {
        self.gate
            .heard_at
            .map_or(0.0, |heard| (time - heard).max(0.0))
    }

    pub fn heard(&self) -> bool {
        self.gate.heard_at.is_some()
    }

    /// It ended, and nothing was said since.
    pub fn ended(&self) -> bool {
        self.full || self.gate.paused
    }
}

/// Whether the owner is speaking during a call: the provider's voice
/// activity when it sends any, else the microphone's level against the room's.
#[derive(Clone, Debug, Default)]
pub struct OwnerSpeech {
    vad_at: Option<f64>,
    has_vad: bool,
    gate: LevelGate,
    loud: bool,
    hold: Option<f64>,
}

impl OwnerSpeech {
    /// `hold`: how long one high score counts; `VAD_HOLD` unless a test stretches it.
    pub fn new(hold: Option<f64>) -> Self {
        OwnerSpeech {
            hold,
            ..Default::default()
        }
    }

    pub fn vad(&mut self, score: f64, now: f64) {
        self.has_vad = true;
        if score >= VAD_ON {
            self.vad_at = Some(now);
        }
    }

    pub fn level(&mut self, level: f32, now: f64) {
        if self.has_vad {
            return;
        }
        match self.gate.feed(level, now) {
            Some(LevelGateEvent::Heard) => self.loud = true,
            Some(LevelGateEvent::Ended) => {
                self.loud = false;
                self.gate = LevelGate::default();
            }
            None => {}
        }
    }

    pub fn speaking(&self, now: f64) -> bool {
        if !self.has_vad {
            return self.loud;
        }
        let hold = self.hold.unwrap_or(VAD_HOLD);
        self.vad_at.is_some_and(|at| now - at <= hold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fixture() -> Value {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/kit/voice_level.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Each trace is `[level, time]` readings and the event each gave.
    #[test]
    fn gates_hear_what_both_apps_heard() {
        let fixture = fixture();
        for case in fixture["gate"].as_array().unwrap() {
            let mut gate = LevelGate::default();
            let got: Vec<Value> = case["feed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let event = gate.feed(r[0].as_f64().unwrap() as f32, r[1].as_f64().unwrap());
                    serde_json::to_value(event).unwrap()
                })
                .collect();
            assert_eq!(
                got,
                case["events"].as_array().unwrap().clone(),
                "{}",
                case["name"]
            );
        }
        for case in fixture["turn"].as_array().unwrap() {
            let mut turn = LevelTurn::new(case["limit"].as_f64().unwrap());
            let mut got = Vec::new();
            for r in case["feed"].as_array().unwrap() {
                let time = r[1].as_f64().unwrap();
                if let Some(event) = turn.feed(r[0].as_f64().unwrap() as f32, time) {
                    got.push((serde_json::to_value(event).unwrap(), time));
                }
            }
            let want: Vec<(Value, f64)> = case["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| (e[0].clone(), e[1].as_f64().unwrap()))
                .collect();
            assert_eq!(got, want, "{}", case["name"]);
        }
        for case in fixture["levels"].as_array().unwrap() {
            let rms = case["rms"].as_f64().unwrap() as f32;
            let level = case["level"].as_f64().unwrap() as f32;
            assert!((mic_level(rms) - level).abs() < 1e-4, "{rms}");
        }
    }

    #[test]
    fn owner_speech_follows_the_providers_activity_once_it_sends_any() {
        let mut speech = OwnerSpeech::new(None);
        for i in 0..5 {
            speech.level(0.05, i as f64 * 0.1);
        }
        for i in 5..12 {
            speech.level(0.8, i as f64 * 0.1);
        }
        assert!(speech.speaking(1.2));
        speech.vad(0.9, 1.3);
        assert!(speech.speaking(1.6));
        assert!(!speech.speaking(1.8));
        speech.vad(0.2, 1.9);
        speech.level(0.9, 2.0);
        assert!(!speech.speaking(2.0));
    }
}
