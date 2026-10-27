//! The recording overlay: a passive layer-shell card that never takes the
//! keyboard or pointer. Clicks pass through it, typing stays where it was,
//! and every ending closes it on its own. While it records or transcribes, a
//! Hyprland bind on the cancel key discards the recording.
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use muxscope_dictation::frontend::{Control, Event, Input};
use std::sync::mpsc::Sender;

use muxscope_hyprland_ui::theme::{self, Theme};

use crate::{cancel::Cancel, settings::Settings};

const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// In the top-right corner, below any bar, clear of the input fields and
/// prompts dictation goes to.
const EDGE_MARGIN: f64 = 16.0;
const WAVEFORM_VALUES: usize = 18;
/// The card's width in the design every dimension is drawn at.
const DESIGN_WIDTH: f64 = 468.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPhase {
    Starting,
    Listening,
    Transcribing,
    Completed,
    Error,
    Canceled,
}

impl OverlayPhase {
    pub fn title(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Listening => "Listening",
            Self::Transcribing => "Transcribing",
            Self::Completed => "Pasted",
            Self::Error => "Dictation failed",
            Self::Canceled => "Canceled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Waveform {
    values: [f64; WAVEFORM_VALUES],
    envelope: f64,
    motion_phase: f64,
}

impl Default for Waveform {
    fn default() -> Self {
        Self {
            values: [0.0; WAVEFORM_VALUES],
            envelope: 0.0,
            motion_phase: 0.0,
        }
    }
}

impl Waveform {
    pub fn tick(&mut self, phase: OverlayPhase, input_level: u16, animation_ms: u32) {
        let motion_step = motion_step(animation_ms);
        self.motion_phase = (self.motion_phase + motion_step).rem_euclid(10_000.0);
        match phase {
            OverlayPhase::Starting | OverlayPhase::Listening => {
                let target = f64::from(input_level.min(1_000)) / 1_000.0;
                let response = if target > self.envelope { 0.72 } else { 0.18 };
                self.envelope += (target - self.envelope) * response;
                if target == 0.0 {
                    self.envelope *= 0.86;
                }
                for (index, value) in self.values.iter_mut().enumerate() {
                    let spatial = 0.62
                        + 0.38 * ((index as f64 * 0.83 + self.motion_phase * 0.21).sin().abs());
                    *value = (self.envelope * spatial).clamp(0.0, 1.0);
                }
            }
            OverlayPhase::Transcribing => {
                self.envelope += (0.62 - self.envelope) * 0.18;
                for (index, value) in self.values.iter_mut().enumerate() {
                    let position = index as f64 / WAVEFORM_VALUES as f64;
                    let pulse =
                        ((position * PI * 2.0 - self.motion_phase * 0.18).sin() + 1.0) * 0.5;
                    *value = 0.12 + pulse * 0.52;
                }
            }
            OverlayPhase::Completed | OverlayPhase::Canceled => {
                if animation_ms == 0 {
                    self.envelope = 0.0;
                    self.values.fill(0.0);
                } else {
                    let decay = 0.72_f64.powf(motion_step);
                    self.envelope *= decay;
                    for value in &mut self.values {
                        *value *= decay;
                    }
                }
            }
            OverlayPhase::Error => {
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

    fn motion_phase(&self) -> f64 {
        self.motion_phase
    }
}

fn motion_step(animation_ms: u32) -> f64 {
    if animation_ms == 0 {
        0.0
    } else {
        300.0 / f64::from(animation_ms)
    }
}

struct ViewState {
    phase: OverlayPhase,
    recording_ms: u64,
    input_level: u16,
    title: String,
    detail: String,
    waveform: Waveform,
    theme: Theme,
    close_at: Option<Instant>,
}

impl ViewState {
    fn new(theme: Theme) -> Self {
        Self {
            phase: OverlayPhase::Starting,
            recording_ms: 0,
            input_level: 0,
            title: OverlayPhase::Starting.title().into(),
            detail: "Opening microphone…".into(),
            waveform: Waveform::default(),
            theme,
            close_at: None,
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Listening {
                recording_ms,
                input_level,
                message,
            } => {
                self.phase = OverlayPhase::Listening;
                self.recording_ms = recording_ms;
                self.input_level = input_level;
                self.title = OverlayPhase::Listening.title().into();
                self.detail = message.unwrap_or_else(|| "Press the shortcut again to paste".into());
            }
            Event::Transcribing => {
                self.phase = OverlayPhase::Transcribing;
                self.input_level = 0;
                self.title = OverlayPhase::Transcribing.title().into();
                self.detail = "Finishing your transcript…".into();
            }
            Event::Completed { title, message } => {
                self.phase = OverlayPhase::Completed;
                self.title = title;
                self.detail = message;
                self.close_at = Some(Instant::now() + Duration::from_millis(480));
            }
            Event::Error { message } => {
                self.phase = OverlayPhase::Error;
                self.title = OverlayPhase::Error.title().into();
                self.detail = message;
                self.close_at = Some(Instant::now() + Duration::from_millis(2_400));
            }
            Event::Canceled => {
                self.phase = OverlayPhase::Canceled;
                self.title = OverlayPhase::Canceled.title().into();
                self.detail = "Recording canceled".into();
                self.close_at = Some(Instant::now() + Duration::from_millis(160));
            }
        }
    }
}

#[derive(Clone)]
struct ScaledWidgets {
    window: gtk::Window,
    outer: gtk::Box,
    card: gtk::Box,
    top: gtk::Box,
    status_group: gtk::Box,
    footer: gtk::Box,
    dot: gtk::DrawingArea,
    waveform: gtk::DrawingArea,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Geometry {
    margin: i32,
    card_spacing: i32,
    top_spacing: i32,
    status_spacing: i32,
    footer_spacing: i32,
    dot_size: i32,
    waveform_width: i32,
    waveform_height: i32,
    card_width: i32,
    card_height: i32,
    window_width: i32,
    window_height: i32,
}

impl Geometry {
    /// At Noctalia's `scale`, for a card `size` times the design's.
    fn new(scale: f64, size: f64) -> Self {
        let scale = scale * size;
        Self {
            margin: scaled(26.0, scale),
            card_spacing: scaled(16.0, scale),
            top_spacing: scaled(10.0, scale),
            status_spacing: scaled(9.0, scale),
            footer_spacing: scaled(7.0, scale),
            dot_size: scaled(12.0, scale),
            waveform_width: scaled(416.0, scale),
            waveform_height: scaled(88.0, scale),
            card_width: scaled(468.0, scale),
            card_height: scaled(224.0, scale),
            window_width: scaled(520.0, scale),
            window_height: scaled(276.0, scale),
        }
    }
}

impl ScaledWidgets {
    fn apply(&self, theme: &Theme, size: f64) {
        let geometry = Geometry::new(theme.scale, size);
        self.outer.set_margin_top(geometry.margin);
        self.outer.set_margin_bottom(geometry.margin);
        self.outer.set_margin_start(geometry.margin);
        self.outer.set_margin_end(geometry.margin);
        self.card.set_spacing(geometry.card_spacing);
        self.top.set_spacing(geometry.top_spacing);
        self.status_group.set_spacing(geometry.status_spacing);
        self.footer.set_spacing(geometry.footer_spacing);
        self.dot.set_content_width(geometry.dot_size);
        self.dot.set_content_height(geometry.dot_size);
        self.waveform.set_content_width(geometry.waveform_width);
        self.waveform.set_content_height(geometry.waveform_height);
        self.card
            .set_size_request(geometry.card_width, geometry.card_height);
        self.window
            .set_default_size(geometry.window_width, geometry.window_height);
    }
}

pub fn run(events: Receiver<Event>, controls: Sender<Input>, settings: &Settings) -> Result<()> {
    gtk::init().context("could not initialize GTK")?;
    if !gtk4_layer_shell::is_supported() {
        bail!("gtk4-layer-shell is not supported by this Wayland compositor");
    }

    let size = f64::from(settings.width_px) / DESIGN_WIDTH;
    let opacity = settings.opacity;
    let (theme_updates, _theme_watch) =
        theme::watch(settings.colors_file.clone(), settings.settings_file.clone())?;
    let state = Rc::new(RefCell::new(ViewState::new(Theme::default())));
    // The cancel key, from when the overlay shows until the session ends.
    let cancel: Rc<RefCell<Option<Cancel>>> = Rc::default();
    let main_loop = glib::MainLoop::new(None, false);
    let provider = gtk::CssProvider::new();
    let display = gdk::Display::default().context("no Wayland display is available")?;
    apply_css(&provider, &state.borrow().theme, size, opacity);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let window = gtk::Window::builder()
        .decorated(false)
        .resizable(false)
        .focusable(false)
        .build();
    window.add_css_class("dictation-overlay");
    window.init_layer_shell();
    window.set_namespace(Some("muxscope-dictation"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(0);
    for edge in [Edge::Top, Edge::Right] {
        window.set_anchor(edge, true);
        window.set_margin(edge, scaled(EDGE_MARGIN, state.borrow().theme.scale));
    }
    // An empty input region: the pointer goes to whatever is beneath.
    window.connect_map(|window| {
        if let Some(surface) = window.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    });

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let card = gtk::Box::new(
        gtk::Orientation::Vertical,
        scaled(16.0, state.borrow().theme.scale),
    );
    card.add_css_class("dictation-card");
    let top = gtk::Box::new(
        gtk::Orientation::Horizontal,
        scaled(10.0, state.borrow().theme.scale),
    );
    let status_group = gtk::Box::new(
        gtk::Orientation::Horizontal,
        scaled(9.0, state.borrow().theme.scale),
    );
    let dot = gtk::DrawingArea::new();
    dot.set_content_width(scaled(12.0, state.borrow().theme.scale));
    dot.set_content_height(scaled(12.0, state.borrow().theme.scale));
    let title = gtk::Label::new(Some(OverlayPhase::Starting.title()));
    title.add_css_class("dictation-title");
    title.set_xalign(0.0);
    let elapsed = gtk::Label::new(Some("00:00"));
    elapsed.add_css_class("dictation-elapsed");
    elapsed.set_xalign(1.0);
    status_group.set_hexpand(true);
    status_group.append(&dot);
    status_group.append(&title);
    top.append(&status_group);
    top.append(&elapsed);

    let waveform = gtk::DrawingArea::new();
    waveform.set_content_width(scaled(416.0, state.borrow().theme.scale));
    waveform.set_content_height(scaled(88.0, state.borrow().theme.scale));
    waveform.set_hexpand(true);
    waveform.set_vexpand(true);

    let footer = gtk::Box::new(
        gtk::Orientation::Horizontal,
        scaled(7.0, state.borrow().theme.scale),
    );
    footer.set_halign(gtk::Align::Center);
    let detail = gtk::Label::new(Some("Opening microphone…"));
    detail.add_css_class("dictation-detail");
    detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
    detail.set_max_width_chars(60);
    footer.append(&detail);

    card.append(&top);
    card.append(&waveform);
    card.append(&footer);
    outer.append(&card);
    window.set_child(Some(&outer));
    let scaled_widgets = ScaledWidgets {
        window: window.clone(),
        outer: outer.clone(),
        card: card.clone(),
        top: top.clone(),
        status_group: status_group.clone(),
        footer: footer.clone(),
        dot: dot.clone(),
        waveform: waveform.clone(),
    };
    scaled_widgets.apply(&state.borrow().theme, size);

    {
        let state = Rc::clone(&state);
        waveform.set_draw_func(move |_area, context, width, height| {
            draw_waveform(context, width, height, &state.borrow());
        });
    }
    {
        let state = Rc::clone(&state);
        dot.set_draw_func(move |_area, context, width, height| {
            draw_status_dot(context, width, height, &state.borrow());
        });
    }

    {
        let controls = controls.clone();
        window.connect_close_request(move |_window| {
            let _ = controls.send(Input::Control {
                control: Control::Cancel,
            });
            glib::Propagation::Stop
        });
    }

    {
        let state = Rc::clone(&state);
        let window = window.clone();
        let scaled_widgets = scaled_widgets.clone();
        let title = title.clone();
        let elapsed = elapsed.clone();
        let detail = detail.clone();
        let waveform = waveform.clone();
        let dot = dot.clone();
        let main_loop = main_loop.clone();
        let cancel = Rc::clone(&cancel);
        glib::timeout_add_local(FRAME_INTERVAL, move || {
            let mut disconnected = false;
            loop {
                match events.try_recv() {
                    Ok(event) => state.borrow_mut().apply(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }

            let mut state = state.borrow_mut();
            if disconnected
                && !matches!(
                    state.phase,
                    OverlayPhase::Completed | OverlayPhase::Error | OverlayPhase::Canceled
                )
            {
                state.apply(Event::Error {
                    message: "The dictation session stopped unexpectedly".into(),
                });
            }
            while let Ok(theme) = theme_updates.try_recv() {
                if theme != state.theme {
                    state.theme = theme;
                    apply_css(&provider, &state.theme, size, opacity);
                    scaled_widgets.apply(&state.theme, size);
                    for edge in [Edge::Top, Edge::Right] {
                        window.set_margin(edge, scaled(EDGE_MARGIN, state.theme.scale));
                    }
                }
            }
            let phase = state.phase;
            if matches!(
                phase,
                OverlayPhase::Completed | OverlayPhase::Error | OverlayPhase::Canceled
            ) {
                cancel.borrow_mut().take();
            }
            let input_level = state.input_level;
            let animation_ms = state.theme.animation_ms;
            state.waveform.tick(phase, input_level, animation_ms);

            title.set_text(&state.title);
            elapsed.set_text(&format_elapsed(state.recording_ms));
            detail.set_text(&state.detail);
            waveform.queue_draw();
            dot.queue_draw();

            if state
                .close_at
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                window.set_visible(false);
                main_loop.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    window.present();
    if !settings.cancel_key.is_empty() {
        match Cancel::bind(&settings.cancel_key) {
            Ok(bound) => *cancel.borrow_mut() = Some(bound),
            Err(error) => eprintln!("muxscope-dictation-hyprland: {error:#}"),
        }
    }
    main_loop.run();
    cancel.borrow_mut().take();
    Ok(())
}

fn apply_css(provider: &gtk::CssProvider, theme: &Theme, size: f64, opacity: f64) {
    provider.load_from_string(&css(theme, size, opacity));
}

/// Text shrinks less than the card, so a small one stays readable.
fn css(theme: &Theme, size: f64, opacity: f64) -> String {
    let (box_px, text_px) = (
        |value: f64| theme.px(value * size),
        |value: f64| theme.px(value * size.sqrt()),
    );
    format!(
        "
        window.dictation-overlay {{
            background: transparent;
            color: {on_surface};
        }}
        .dictation-card {{
            background-color: {surface};
            border: {border}px solid {outline};
            border-radius: {radius}px;
            padding: {padding_top}px {padding_horizontal}px {padding_bottom}px;
            {shadow}
        }}
        .dictation-title {{
            color: {on_surface};
            font-size: {title_size}px;
            font-weight: 600;
        }}
        .dictation-elapsed {{
            color: {on_surface};
            font-family: monospace;
            font-size: {elapsed_size}px;
            font-weight: 600;
            font-feature-settings: \"tnum\";
        }}
        .dictation-detail {{
            color: {on_surface_variant};
            font-size: {detail_size}px;
        }}
        .dictation-key {{
            color: {primary};
            font-size: {detail_size}px;
            font-weight: 600;
        }}
        ",
        on_surface = theme.on_surface.css(),
        surface = theme.surface.css_alpha(opacity),
        outline = theme.outline.css(),
        radius = theme.radius * size,
        border = box_px(2.0).max(1.0),
        padding_top = box_px(22.0),
        padding_horizontal = box_px(26.0),
        padding_bottom = box_px(18.0),
        shadow = theme.shadow_css(opacity),
        on_surface_variant = theme.on_surface_variant.css(),
        primary = theme.primary.css(),
        title_size = text_px(17.0),
        elapsed_size = text_px(15.0),
        detail_size = text_px(13.0),
    )
}

fn draw_status_dot(context: &cairo::Context, width: i32, height: i32, state: &ViewState) {
    let color = match state.phase {
        OverlayPhase::Error | OverlayPhase::Canceled => state.theme.error,
        _ => state.theme.primary,
    };
    let pulse = if matches!(
        state.phase,
        OverlayPhase::Starting | OverlayPhase::Listening
    ) && state.theme.animation_ms != 0
    {
        0.86 + 0.14 * (state.waveform.motion_phase() * 0.16).sin().abs()
    } else {
        1.0
    };
    let radius = f64::from(width.min(height)) * 0.34 * pulse;
    let (red, green, blue) = color.unit_rgb();
    context.set_source_rgb(red, green, blue);
    context.arc(
        f64::from(width) / 2.0,
        f64::from(height) / 2.0,
        radius,
        0.0,
        PI * 2.0,
    );
    let _ = context.fill();
}

fn draw_waveform(context: &cairo::Context, width: i32, height: i32, state: &ViewState) {
    let values = state.waveform.values();
    let total_bars = values.len() * 2;
    let slot = f64::from(width) / total_bars as f64;
    let bar_width = (slot * 0.56).max(2.0 * state.theme.scale);
    let center = f64::from(height) / 2.0;
    let maximum_height = (f64::from(height) - 8.0 * state.theme.scale).max(8.0 * state.theme.scale);
    let active_color = if state.phase == OverlayPhase::Error {
        state.theme.error
    } else {
        state.theme.primary
    };
    let (bed_red, bed_green, bed_blue) = state.theme.surface_variant.unit_rgb();
    let (red, green, blue) = active_color.unit_rgb();

    for index in 0..total_bars {
        let value_index = if index < values.len() {
            values.len() - 1 - index
        } else {
            index - values.len()
        };
        let x = index as f64 * slot + (slot - bar_width) / 2.0;
        let bed_height = 5.0 * state.theme.scale;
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

        let active_height =
            (5.0 * state.theme.scale + values[value_index] * maximum_height).min(maximum_height);
        context.set_source_rgb(red, green, blue);
        rounded_rectangle(
            context,
            x,
            center - active_height / 2.0,
            bar_width,
            active_height,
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

fn scaled(value: f64, scale: f64) -> i32 {
    (value * scale).round().clamp(1.0, f64::from(i32::MAX)) as i32
}

pub fn format_elapsed(milliseconds: u64) -> String {
    let total_seconds = milliseconds / 1_000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes:02}:{seconds:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_uses_real_level_with_smoothing_and_decay() {
        let mut waveform = Waveform::default();

        waveform.tick(OverlayPhase::Listening, 800, 300);
        let loud = waveform.values().to_vec();
        waveform.tick(OverlayPhase::Listening, 0, 300);
        let decayed = waveform.values().to_vec();

        assert!(loud.iter().any(|value| *value > 0.5));
        assert!(decayed.iter().any(|value| *value > 0.0));
        assert!(
            decayed.iter().sum::<f64>() < loud.iter().sum::<f64>(),
            "silence must decay rather than freeze the waveform"
        );
    }

    #[test]
    fn disabled_motion_is_static_while_speed_tracks_noctalia_duration() {
        let mut waveform = Waveform::default();
        waveform.tick(OverlayPhase::Transcribing, 0, 0);
        let static_values = waveform.values().to_vec();
        for _ in 0..8 {
            waveform.tick(OverlayPhase::Transcribing, 0, 0);
        }

        assert_eq!(waveform.values(), static_values);
        assert_eq!(motion_step(0), 0.0);
        assert_eq!(motion_step(600), 0.5);
        assert_eq!(motion_step(300), 1.0);
        assert_eq!(motion_step(75), 4.0);
    }

    #[test]
    fn every_widget_dimension_tracks_live_noctalia_scale() {
        assert_eq!(Geometry::new(3.0, 0.5), Geometry::new(1.5, 1.0));
        assert_eq!(
            Geometry::new(1.5, 1.0),
            Geometry {
                margin: 39,
                card_spacing: 24,
                top_spacing: 15,
                status_spacing: 14,
                footer_spacing: 11,
                dot_size: 18,
                waveform_width: 624,
                waveform_height: 132,
                card_width: 702,
                card_height: 336,
                window_width: 780,
                window_height: 414,
            }
        );
    }

    #[test]
    fn every_ending_closes_the_overlay_on_its_own() {
        for ending in [
            Event::Completed {
                title: "Pasted".into(),
                message: "Transcript pasted".into(),
            },
            Event::Error {
                message: "No microphone signal was detected".into(),
            },
            Event::Canceled,
        ] {
            let mut state = ViewState::new(Theme::default());
            state.apply(Event::Listening {
                recording_ms: 10,
                input_level: 400,
                message: None,
            });
            assert!(state.close_at.is_none());
            state.apply(ending);
            assert!(
                state
                    .close_at
                    .is_some_and(|at| at <= Instant::now() + Duration::from_secs(3))
            );
        }
    }

    #[test]
    fn every_phase_has_explicit_text_and_elapsed_time_is_tabular() {
        assert_eq!(OverlayPhase::Listening.title(), "Listening");
        assert_eq!(OverlayPhase::Transcribing.title(), "Transcribing");
        assert_eq!(OverlayPhase::Completed.title(), "Pasted");
        assert_eq!(OverlayPhase::Error.title(), "Dictation failed");
        assert_eq!(format_elapsed(0), "00:00");
        assert_eq!(format_elapsed(65_432), "01:05");
    }
}
