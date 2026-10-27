//! The dictation card: what a running dictation shows, first in the HUD and
//! only while there is one. The dictation plugin reports each change to the
//! worker, and the card follows the worker's `dictation` events. It shows,
//! never controls: a shortcut or the cancel key ends the recording.
use anyhow::{Result, ensure};
use gtk::{cairo, glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::{
    panel::{self, Card},
    theme::Theme,
};
use muxscope_protocol::{Client, Dictation, Heartbeat, Topic};
use muxscope_ui_common::{
    icons::{Icon, IconSet},
    plugin::control_socket,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    f64::consts::{FRAC_PI_2, PI},
    rc::Rc,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

pub const ID: &str = "dictation";
pub const TITLE: &str = "Dictation";
pub const ICON: Icon = Icon::Microphone;
const FRAME: Duration = Duration::from_millis(33);
const READ: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(1);
const WATCHDOG: Duration = Duration::from_secs(120);
const WAVEFORM_VALUES: usize = 18;
/// The waveform's height before Noctalia's scale.
const WAVEFORM_HEIGHT: f64 = 44.0;

/// The latest dictation the worker has, and when it was reported.
pub struct Reading {
    state: Option<Dictation>,
    at: Instant,
}

/// The worker's dictation, reread on each change on a thread of its own. A
/// lost worker connection ends the feed, and with it the plugin.
pub fn feed() -> Result<Receiver<Result<Reading, String>>> {
    let client = Client::connect(&control_socket()?, "hud-hyprland")?;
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

/// How long an ending stays before the card goes.
fn lingers(state: &Dictation) -> Option<Duration> {
    match state {
        Dictation::Completed { .. } => Some(Duration::from_millis(480)),
        Dictation::Error { .. } => Some(Duration::from_millis(2_400)),
        Dictation::Canceled => Some(Duration::from_millis(160)),
        Dictation::Listening { .. } | Dictation::Transcribing => None,
    }
}

fn shows(reading: &Reading) -> bool {
    reading
        .state
        .as_ref()
        .is_some_and(|state| lingers(state).is_none_or(|linger| reading.at.elapsed() < linger))
}

/// What the card draws from.
struct View {
    reading: Reading,
    waveform: Waveform,
    theme: Theme,
}

pub struct Display {
    feed: Receiver<Result<Reading, String>>,
    view: Rc<RefCell<View>>,
    waveform: gtk::DrawingArea,
    detail: gtk::Label,
    microphone: String,
    animating: Rc<Cell<bool>>,
}

impl Display {
    /// Draw into `card`, which starts hidden.
    pub fn new(card: &mut Card, icons: &IconSet) -> Result<Self> {
        let waveform = gtk::DrawingArea::new();
        waveform.set_hexpand(true);
        waveform.set_content_height(Theme::default().px(WAVEFORM_HEIGHT).round() as i32);
        let detail = gtk::Label::new(None);
        detail.add_css_class("panel-muted");
        panel::fill(&detail);
        card.body.append(&waveform);
        card.body.append(&detail);
        card.set_hidden(true);
        let view = Rc::new(RefCell::new(View {
            reading: Reading {
                state: None,
                at: Instant::now(),
            },
            waveform: Waveform::default(),
            theme: Theme::default(),
        }));
        {
            let view = view.clone();
            waveform.set_draw_func(move |_, context, width, height| {
                let view = view.borrow();
                draw_waveform(context, width, height, &view);
            });
        }
        Ok(Self {
            feed: feed()?,
            view,
            waveform,
            detail,
            microphone: icons.get(ICON).into(),
            animating: Rc::default(),
        })
    }

    /// Follow the worker; the card shows while a dictation runs, and its
    /// ending for a moment after.
    pub fn poll(&mut self, card: &mut Card, theme: &Theme) -> Result<()> {
        let mut newest = None;
        loop {
            match self.feed.try_recv() {
                Ok(Ok(reading)) => newest = Some(reading),
                Ok(Err(error)) => anyhow::bail!(error),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => anyhow::bail!("The dictation feed stopped"),
            }
        }
        let mut view = self.view.borrow_mut();
        if let Some(reading) = newest {
            view.reading = reading;
        }
        if view.theme != *theme {
            view.theme = theme.clone();
            self.waveform
                .set_content_height(theme.px(WAVEFORM_HEIGHT).round() as i32);
        }
        let shown = shows(&view.reading);
        if shown {
            if let Some(state) = &view.reading.state {
                card.header.icon.set_text(&self.microphone);
                card.header.title.set_text(title(state));
                card.header.summary.set_text(&match state {
                    Dictation::Listening { recording_ms, .. } => elapsed(*recording_ms),
                    _ => String::new(),
                });
                self.detail.set_text(&detail(state));
            }
            if !self.animating.replace(true) {
                self.animate();
            }
        }
        card.set_hidden(!shown);
        Ok(())
    }

    /// Move the waveform each frame while the card shows.
    fn animate(&self) {
        let (view, waveform, animating) = (
            self.view.clone(),
            self.waveform.clone(),
            self.animating.clone(),
        );
        glib::timeout_add_local(FRAME, move || {
            let mut view = view.borrow_mut();
            if !shows(&view.reading) {
                animating.set(false);
                return glib::ControlFlow::Break;
            }
            let (state, animation_ms) = (view.reading.state.clone(), view.theme.animation_ms);
            if let Some(state) = state {
                view.waveform.tick(&state, animation_ms);
            }
            waveform.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

fn title(state: &Dictation) -> &str {
    match state {
        Dictation::Listening { .. } => "Listening",
        Dictation::Transcribing => "Transcribing",
        Dictation::Completed { title, .. } => title,
        Dictation::Error { .. } => "Dictation failed",
        Dictation::Canceled => "Canceled",
    }
}

fn detail(state: &Dictation) -> String {
    match state {
        Dictation::Listening { message, .. } => message
            .clone()
            .unwrap_or_else(|| "Press the shortcut again to paste".into()),
        Dictation::Transcribing => "Finishing your transcript…".into(),
        Dictation::Completed { message, .. } | Dictation::Error { message } => message.clone(),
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
            Dictation::Transcribing => {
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

/// The values mirrored from the middle out, each bar on a dim bed.
fn draw_waveform(context: &cairo::Context, width: i32, height: i32, view: &View) {
    let theme = &view.theme;
    let values = view.waveform.values();
    let bars = values.len() * 2;
    let slot = f64::from(width) / bars as f64;
    let bar_width = (slot * 0.56).max(2.0 * theme.scale);
    let center = f64::from(height) / 2.0;
    let tallest = (f64::from(height) - 4.0 * theme.scale).max(4.0 * theme.scale);
    let bed_height = 4.0 * theme.scale;
    let active = match view.reading.state {
        Some(Dictation::Error { .. }) => theme.error,
        _ => theme.primary,
    };
    let (bed_red, bed_green, bed_blue) = theme.surface_variant.unit_rgb();
    let (red, green, blue) = active.unit_rgb();
    for index in 0..bars {
        let value = if index < values.len() {
            values[values.len() - 1 - index]
        } else {
            values[index - values.len()]
        };
        let x = index as f64 * slot + (slot - bar_width) / 2.0;
        context.set_source_rgba(bed_red, bed_green, bed_blue, 0.92);
        rounded_rectangle(
            context,
            x,
            center - bed_height / 2.0,
            bar_width,
            bed_height,
            bar_width / 2.0,
        );
        let _ = context.fill();
        let bar_height = (bed_height + value * tallest).min(tallest);
        context.set_source_rgb(red, green, blue);
        rounded_rectangle(
            context,
            x,
            center - bar_height / 2.0,
            bar_width,
            bar_height,
            bar_width / 2.0,
        );
        let _ = context.fill();
    }
}

fn rounded_rectangle(
    context: &cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    context.new_sub_path();
    context.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    context.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    context.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    context.close_path();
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
        let failed = || Dictation::Error {
            message: "x".into(),
        };
        assert!(shows(&reading(Some(failed()), 100)));
        assert!(!shows(&reading(Some(failed()), 5_000)));
        assert!(!shows(&reading(Some(Dictation::Canceled), 1_000)));
        assert_eq!(elapsed(83_400), "01:23");
    }
}
