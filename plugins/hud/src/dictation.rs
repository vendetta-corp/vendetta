//! A running dictation, as the dictation plugin reports it to the worker:
//! the card a HUD shows first, only while there is one and its ending for a
//! moment after, longer when the recording was kept to send again. It shows,
//! never controls: a shortcut or the cancel key ends the recording.
use anyhow::{Result, ensure};
use muxscope_protocol::{Client, Dictation, Heartbeat, Topic};
use muxscope_ui_common::{icons::Icon, plugin::control_socket};
use serde::Deserialize;
use serde_json::json;
use std::{
    f64::consts::PI,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub const ID: &str = "dictation";
pub const TITLE: &str = "Dictation";
pub const ICON: Icon = Icon::Microphone;
const READ: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(1);
const WATCHDOG: Duration = Duration::from_secs(120);
const WAVEFORM_VALUES: usize = 18;

/// The latest dictation the worker has, and when it was reported.
pub struct Reading {
    pub state: Option<Dictation>,
    pub at: Instant,
}

/// The worker's dictation, reread on each change on a thread of its own. A
/// lost worker connection ends the feed, and with it the plugin.
pub fn feed() -> Result<Receiver<Result<Reading, String>>> {
    let client = Client::connect(&control_socket()?, "hud")?;
    client.subscribe(&[Topic::Dictation, Topic::Resync])?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("hud-dictation".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("HUD dictation", WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    if sender.send(Ok(read(&client)?)).is_err() {
                        return Ok(());
                    }
                    loop {
                        heartbeat.beat();
                        ensure!(!client.closed(), "Control connection closed");
                        if client.next_event(WAIT)?.is_some() {
                            // Changes that came together are read once.
                            client.drain_events()?;
                            break;
                        }
                    }
                }
            })();
            if let Err(error) = result {
                let _ = sender.send(Err(format!("{error:#}")));
            }
        })?;
    Ok(receiver)
}

fn read(client: &Client) -> Result<Reading> {
    #[derive(Deserialize)]
    struct State {
        state: Option<Dictation>,
        age_ms: u64,
    }
    let read: State =
        serde_json::from_value(client.call_timeout("dictation_state", json!({}), READ)?)?;
    let now = Instant::now();
    Ok(Reading {
        state: read.state,
        at: now
            .checked_sub(Duration::from_millis(read.age_ms))
            .unwrap_or(now),
    })
}

/// How long an ending stays before the card goes: long enough to read where
/// the transcript went, or that a failed recording was kept and why.
fn lingers(state: &Dictation) -> Option<Duration> {
    match state {
        Dictation::Completed { message, .. } => Some(Duration::from_millis(
            (1_000 + 30 * message.chars().count() as u64).min(4_000),
        )),
        Dictation::Error {
            message,
            kept: Some(_),
        } => Some(Duration::from_millis(
            (2_000 + 40 * message.chars().count() as u64).min(10_000),
        )),
        Dictation::Error { kept: None, .. } => Some(Duration::from_millis(2_400)),
        Dictation::Canceled => Some(Duration::from_millis(160)),
        Dictation::Listening { .. } | Dictation::Transcribing | Dictation::Sending { .. } => None,
    }
}

pub fn shows(reading: &Reading) -> bool {
    reading
        .state
        .as_ref()
        .is_some_and(|state| lingers(state).is_none_or(|linger| reading.at.elapsed() < linger))
}

pub fn title(state: &Dictation) -> &str {
    match state {
        Dictation::Listening { .. } => "Listening",
        Dictation::Transcribing => "Transcribing",
        Dictation::Sending { .. } => "Sending",
        Dictation::Completed { title, .. } => title,
        Dictation::Error { kept: Some(_), .. } => "Kept to send again",
        Dictation::Error { kept: None, .. } => "Dictation failed",
        Dictation::Canceled => "Canceled",
    }
}

pub fn detail(state: &Dictation) -> String {
    match state {
        Dictation::Listening { message, .. } => message
            .clone()
            .unwrap_or_else(|| "Press the shortcut again to paste".into()),
        Dictation::Transcribing => "Finishing your transcript…".into(),
        Dictation::Sending { agent } => format!("To {agent}…"),
        Dictation::Completed { message, .. } | Dictation::Error { message, .. } => message.clone(),
        Dictation::Canceled => "Recording canceled".into(),
    }
}

pub fn elapsed(milliseconds: u64) -> String {
    let seconds = milliseconds / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Bars that follow the microphone while listening, pulse while
/// transcribing, and fade at the end, at Noctalia's animation speed.
#[derive(Debug, Clone)]
pub struct Waveform {
    values: [f64; WAVEFORM_VALUES],
    envelope: f64,
    motion: f64,
}

impl Default for Waveform {
    fn default() -> Self {
        Self {
            values: [0.0; WAVEFORM_VALUES],
            envelope: 0.0,
            motion: 0.0,
        }
    }
}

impl Waveform {
    pub fn tick(&mut self, state: &Dictation, animation_ms: u32) {
        let step = motion_step(animation_ms);
        self.motion = (self.motion + step).rem_euclid(10_000.0);
        match state {
            Dictation::Listening { input_level, .. } => {
                let target = f64::from((*input_level).min(1_000)) / 1_000.0;
                let response = if target > self.envelope { 0.72 } else { 0.18 };
                self.envelope += (target - self.envelope) * response;
                if target == 0.0 {
                    self.envelope *= 0.86;
                }
                for (index, value) in self.values.iter_mut().enumerate() {
                    let spatial =
                        0.62 + 0.38 * ((index as f64 * 0.83 + self.motion * 0.21).sin().abs());
                    *value = (self.envelope * spatial).clamp(0.0, 1.0);
                }
            }
            Dictation::Transcribing | Dictation::Sending { .. } => {
                self.envelope += (0.62 - self.envelope) * 0.18;
                for (index, value) in self.values.iter_mut().enumerate() {
                    let position = index as f64 / WAVEFORM_VALUES as f64;
                    let pulse = ((position * PI * 2.0 - self.motion * 0.18).sin() + 1.0) * 0.5;
                    *value = 0.12 + pulse * 0.52;
                }
            }
            Dictation::Completed { .. } | Dictation::Canceled => {
                if animation_ms == 0 {
                    self.envelope = 0.0;
                    self.values.fill(0.0);
                } else {
                    let decay = 0.72_f64.powf(step);
                    self.envelope *= decay;
                    for value in &mut self.values {
                        *value *= decay;
                    }
                }
            }
            Dictation::Error { .. } => {
                self.envelope *= 0.82;
                for (index, value) in self.values.iter_mut().enumerate() {
                    *value = if index % 3 == 0 { 0.28 } else { 0.08 };
                }
            }
        }
    }

    pub fn values(&self) -> &[f64] {
        &self.values
    }
}

fn motion_step(animation_ms: u32) -> f64 {
    if animation_ms == 0 {
        0.0
    } else {
        300.0 / f64::from(animation_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listening(input_level: u16) -> Dictation {
        Dictation::Listening {
            recording_ms: 0,
            input_level,
            message: None,
        }
    }

    #[test]
    fn the_waveform_follows_the_level_and_decays_in_silence() {
        let mut waveform = Waveform::default();
        waveform.tick(&listening(800), 300);
        let loud = waveform.values().to_vec();
        waveform.tick(&listening(0), 300);
        let quieter = waveform.values().to_vec();
        assert!(loud.iter().any(|value| *value > 0.5));
        assert!(quieter.iter().any(|value| *value > 0.0));
        assert!(quieter.iter().sum::<f64>() < loud.iter().sum::<f64>());
        // Without Noctalia's animation, transcribing holds still.
        let mut still = Waveform::default();
        still.tick(&Dictation::Transcribing, 0);
        let first = still.values().to_vec();
        still.tick(&Dictation::Transcribing, 0);
        assert_eq!(still.values(), first);
        assert_eq!((motion_step(600), motion_step(75)), (0.5, 4.0));
    }

    #[test]
    fn the_card_shows_while_running_and_an_ending_briefly() {
        let now = Instant::now();
        let reading = |state, age| Reading {
            state,
            at: now - Duration::from_millis(age),
        };
        assert!(!shows(&reading(None, 0)));
        assert!(shows(&reading(Some(listening(1)), 60_000)));
        assert!(shows(&reading(Some(Dictation::Transcribing), 60_000)));
        // Where the transcript goes shows until it is there, and then long
        // enough to read.
        let sending = Dictation::Sending {
            agent: "Master".into(),
        };
        assert!(shows(&reading(Some(sending.clone()), 60_000)));
        assert_eq!(
            (title(&sending), detail(&sending).as_str()),
            ("Sending", "To Master…")
        );
        let sent = || Dictation::Completed {
            title: "Sent".into(),
            message: "Sent the transcript to Master".into(),
        };
        assert!(shows(&reading(Some(sent()), 1_500)));
        assert!(!shows(&reading(Some(sent()), 2_000)));
        let failed = || Dictation::Error {
            message: "x".into(),
            kept: None,
        };
        assert!(shows(&reading(Some(failed()), 100)));
        assert!(!shows(&reading(Some(failed()), 5_000)));
        assert_eq!(title(&failed()), "Dictation failed");
        // A kept recording says so, long enough to read why.
        let kept = || Dictation::Error {
            message: "Transcription failed: HTTP 500; kept the recording to send again".into(),
            kept: Some("20261103-212805".into()),
        };
        assert_eq!(title(&kept()), "Kept to send again");
        assert!(shows(&reading(Some(kept()), 4_000)));
        assert!(!shows(&reading(Some(kept()), 10_000)));
        assert!(!shows(&reading(Some(Dictation::Canceled), 1_000)));
        assert_eq!(elapsed(83_400), "01:23");
    }
}
