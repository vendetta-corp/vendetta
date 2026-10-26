use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use muxscope_dictation::frontend::{Control, Event, Input};
use std::sync::mpsc::Sender;

use crate::delivery;
use crate::settings::Settings;
use crate::theme::Theme;

const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const KEY_PROBE_INTERVAL: Duration = Duration::from_millis(50);
const KEY_PROBE_MAX_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const KEYBOARD_DISABLE_GRACE_FRAMES: u64 = 2;
const WAVEFORM_VALUES: usize = 18;
const THEME_RELOAD_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum OverlayEvent {
    Session(Event),
    /// The session wants the keyboard back for a paste; it is answered once
    /// the overlay has handed keyboard focus off.
    ReleaseKeyboard {
        id: u64,
    },
}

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
            Self::Error => "Couldn’t transcribe",
            Self::Canceled => "Canceled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyPressAction {
    Proceed,
    Consume,
    Send(Control),
}

fn is_submit_key(key: gdk::Key) -> bool {
    matches!(
        key,
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
    )
}

fn key_press_action(key: gdk::Key, phase: OverlayPhase) -> KeyPressAction {
    if !matches!(phase, OverlayPhase::Starting | OverlayPhase::Listening) {
        return KeyPressAction::Proceed;
    }
    if key == gdk::Key::Escape {
        return KeyPressAction::Send(Control::Cancel);
    }
    if phase == OverlayPhase::Listening && is_submit_key(key) {
        return KeyPressAction::Consume;
    }
    KeyPressAction::Proceed
}

fn key_release_control(key: gdk::Key, phase: OverlayPhase) -> Option<Control> {
    (phase == OverlayPhase::Listening && is_submit_key(key)).then_some(Control::Stop)
}

fn initial_keyboard_mode() -> KeyboardMode {
    KeyboardMode::OnDemand
}

fn keyboard_modifiers_held(modifiers: gdk::ModifierType) -> bool {
    modifiers.intersects(
        gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::HYPER_MASK
            | gdk::ModifierType::META_MASK,
    )
}

fn keyboard_input_held(key_down: bool, modifiers: gdk::ModifierType) -> bool {
    key_down || keyboard_modifiers_held(modifiers)
}

fn keyboard_mode_for_state(phase: OverlayPhase, keyboard_input_held: bool) -> KeyboardMode {
    if keyboard_input_held {
        return KeyboardMode::Exclusive;
    }

    match phase {
        OverlayPhase::Starting | OverlayPhase::Listening => KeyboardMode::OnDemand,
        OverlayPhase::Transcribing
        | OverlayPhase::Completed
        | OverlayPhase::Error
        | OverlayPhase::Canceled => KeyboardMode::None,
    }
}

fn keyboard_mode_for_handoff(
    phase: OverlayPhase,
    local_input_held: bool,
    terminal_handoff_blocked: bool,
) -> KeyboardMode {
    if local_input_held {
        KeyboardMode::Exclusive
    } else if matches!(phase, OverlayPhase::Starting | OverlayPhase::Listening)
        || terminal_handoff_blocked
    {
        KeyboardMode::OnDemand
    } else {
        KeyboardMode::None
    }
}

fn keyboard_mode_after_local_input(
    phase: OverlayPhase,
    keyboard_input_held: bool,
    current: KeyboardMode,
) -> KeyboardMode {
    if matches!(phase, OverlayPhase::Starting | OverlayPhase::Listening) {
        keyboard_mode_for_state(phase, keyboard_input_held)
    } else {
        current
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyProbeState {
    Pending,
    KeyDown,
    Clear,
    Failed,
}

struct TerminalKeyProbe {
    state: KeyProbeState,
    in_flight: bool,
    consecutive_failures: u32,
    next_at: Instant,
}

impl TerminalKeyProbe {
    fn new(now: Instant) -> Self {
        Self {
            state: KeyProbeState::Pending,
            in_flight: false,
            consecutive_failures: 0,
            next_at: now,
        }
    }

    fn should_start(&self, terminal: bool, now: Instant) -> bool {
        terminal && !self.in_flight && self.state != KeyProbeState::Clear && now >= self.next_at
    }

    fn mark_started(&mut self) {
        self.in_flight = true;
    }

    fn mark_success(&mut self, key_down: bool, now: Instant) {
        self.in_flight = false;
        self.consecutive_failures = 0;
        self.state = if key_down {
            KeyProbeState::KeyDown
        } else {
            KeyProbeState::Clear
        };
        self.next_at = now + KEY_PROBE_INTERVAL;
    }

    fn mark_failed(&mut self, now: Instant) -> bool {
        self.in_flight = false;
        let first_consecutive_failure = self.consecutive_failures == 0;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.state = KeyProbeState::Failed;
        let exponent = self.consecutive_failures.saturating_sub(1).min(6);
        let retry_interval = KEY_PROBE_INTERVAL
            .saturating_mul(1_u32 << exponent)
            .min(KEY_PROBE_MAX_RETRY_INTERVAL);
        self.next_at = now + retry_interval;
        first_consecutive_failure
    }

    fn blocks_handoff(&self, terminal: bool) -> bool {
        terminal && (self.in_flight || self.state != KeyProbeState::Clear)
    }
}

#[derive(Default)]
struct KeyboardDisableHandoff {
    requested_at: Option<u64>,
}

impl KeyboardDisableHandoff {
    fn observe_mode(&mut self, previous: KeyboardMode, desired: KeyboardMode, frame: u64) {
        if desired != KeyboardMode::None {
            self.requested_at = None;
        } else if previous != KeyboardMode::None {
            self.requested_at = Some(frame);
        }
    }

    fn ready(&self, desired: KeyboardMode, frame: u64) -> bool {
        desired == KeyboardMode::None
            && self.requested_at.is_some_and(|requested| {
                frame >= requested.saturating_add(KEYBOARD_DISABLE_GRACE_FRAMES)
            })
    }
}

fn acknowledge_keyboard_releases(
    pending: &mut Vec<u64>,
    keyboard_handoff_ready: bool,
    controls: &Sender<Input>,
) {
    if !keyboard_handoff_ready {
        return;
    }

    for id in pending.drain(..) {
        let _ = controls.send(Input::Response {
            id,
            ok: true,
            outcome: None,
            error: None,
        });
    }
}

fn apply_event_and_queue_keyboard_release(
    state: &Rc<RefCell<ViewState>>,
    event: OverlayEvent,
    pending: &mut Vec<u64>,
) {
    let release = state.borrow_mut().apply(event);
    if let Some(id) = release {
        pending.push(id);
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
    frame: u64,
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
            frame: 0,
            close_at: None,
        }
    }

    fn apply(&mut self, event: OverlayEvent) -> Option<u64> {
        let event = match event {
            OverlayEvent::ReleaseKeyboard { id } => {
                if matches!(self.phase, OverlayPhase::Starting | OverlayPhase::Listening) {
                    self.apply(OverlayEvent::Session(Event::Transcribing));
                }
                return Some(id);
            }
            OverlayEvent::Session(event) => event,
        };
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
                self.detail =
                    message.unwrap_or_else(|| "Shortcut or Enter while focused to submit".into());
                None
            }
            Event::Transcribing => {
                self.phase = OverlayPhase::Transcribing;
                self.input_level = 0;
                self.title = OverlayPhase::Transcribing.title().into();
                self.detail = "Finishing your transcript…".into();
                None
            }
            Event::Completed { title, message } => {
                self.phase = OverlayPhase::Completed;
                self.title = title;
                self.detail = message;
                self.close_at = Some(Instant::now() + Duration::from_millis(480));
                None
            }
            Event::Error { message } => {
                self.phase = OverlayPhase::Error;
                self.title = OverlayPhase::Error.title().into();
                self.detail = message;
                self.close_at = Some(Instant::now() + Duration::from_millis(2_400));
                None
            }
            Event::Canceled => {
                self.phase = OverlayPhase::Canceled;
                self.title = OverlayPhase::Canceled.title().into();
                self.detail = "Recording canceled".into();
                self.close_at = Some(Instant::now() + Duration::from_millis(160));
                None
            }
        }
    }
}

struct ThemeWatch {
    running: Arc<AtomicBool>,
}

impl Drop for ThemeWatch {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

fn watch_theme(
    colors_path: PathBuf,
    settings_path: PathBuf,
) -> Result<(Receiver<Theme>, ThemeWatch)> {
    let (updates, receiver) = mpsc::channel();
    let running = Arc::new(AtomicBool::new(true));
    let thread_running = Arc::clone(&running);
    thread::Builder::new()
        .name("dictation-theme".into())
        .spawn(move || {
            let mut previous = None;
            while thread_running.load(Ordering::Acquire) {
                let theme = Theme::load(&colors_path, &settings_path);
                if previous.as_ref() != Some(&theme) {
                    if updates.send(theme.clone()).is_err() {
                        return;
                    }
                    previous = Some(theme);
                }
                let deadline = Instant::now() + THEME_RELOAD_INTERVAL;
                while thread_running.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        })
        .context("could not start the Noctalia theme loader")?;
    Ok((receiver, ThemeWatch { running }))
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
    fn for_scale(scale: f64) -> Self {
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
    fn apply(&self, theme: &Theme) {
        let geometry = Geometry::for_scale(theme.scale);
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

pub fn run(
    events: Receiver<OverlayEvent>,
    controls: Sender<Input>,
    colors_path: PathBuf,
    settings_path: PathBuf,
    delivery_config: Settings,
) -> Result<()> {
    gtk::init().context("could not initialize GTK")?;
    if !gtk4_layer_shell::is_supported() {
        bail!("gtk4-layer-shell is not supported by this Wayland compositor");
    }

    let (theme_updates, _theme_watch) = watch_theme(colors_path, settings_path)?;
    let state = Rc::new(RefCell::new(ViewState::new(Theme::default())));
    let main_loop = glib::MainLoop::new(None, false);
    let provider = gtk::CssProvider::new();
    let display = gdk::Display::default().context("no Wayland display is available")?;
    apply_css(&provider, &state.borrow().theme);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let window = gtk::Window::builder()
        .decorated(false)
        .resizable(false)
        .focusable(true)
        .build();
    window.add_css_class("dictation-overlay");
    window.init_layer_shell();
    window.set_namespace(Some("muxscope-dictation"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(initial_keyboard_mode());
    window.set_exclusive_zone(0);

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
    detail.set_max_width_chars(54);
    let separator = gtk::Label::new(Some("·"));
    separator.add_css_class("dictation-detail");
    let escape = gtk::Label::new(Some("Esc to cancel (focused)"));
    escape.add_css_class("dictation-key");
    footer.append(&detail);
    footer.append(&separator);
    footer.append(&escape);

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
    scaled_widgets.apply(&state.borrow().theme);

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

    let keyboard_mode = Rc::new(Cell::new(initial_keyboard_mode()));
    let keys_down = Rc::new(RefCell::new(HashSet::new()));
    let submit_keys_down = Rc::new(RefCell::new(HashSet::new()));
    let modifiers_down = Rc::new(Cell::new(gdk::ModifierType::empty()));
    let submission_queued = Rc::new(Cell::new(false));
    let key_controller = gtk::EventControllerKey::new();
    {
        let controls = controls.clone();
        let state = Rc::clone(&state);
        let window = window.clone();
        let keyboard_mode = Rc::clone(&keyboard_mode);
        let keys_down = Rc::clone(&keys_down);
        let submit_keys_down = Rc::clone(&submit_keys_down);
        let modifiers_down = Rc::clone(&modifiers_down);
        key_controller.connect_key_pressed(move |_controller, key, code, modifiers| {
            keys_down.borrow_mut().insert(code);
            modifiers_down.set(modifiers);
            if keyboard_mode.replace(KeyboardMode::Exclusive) != KeyboardMode::Exclusive {
                window.set_keyboard_mode(KeyboardMode::Exclusive);
            }
            match key_press_action(key, state.borrow().phase) {
                KeyPressAction::Proceed => glib::Propagation::Proceed,
                KeyPressAction::Consume => {
                    submit_keys_down.borrow_mut().insert(code);
                    glib::Propagation::Stop
                }
                KeyPressAction::Send(control) => {
                    let _ = controls.send(Input::Control { control });
                    glib::Propagation::Stop
                }
            }
        });
    }
    {
        let controls = controls.clone();
        let state = Rc::clone(&state);
        let window = window.clone();
        let keyboard_mode = Rc::clone(&keyboard_mode);
        let keys_down = Rc::clone(&keys_down);
        let submit_keys_down = Rc::clone(&submit_keys_down);
        let modifiers_down = Rc::clone(&modifiers_down);
        let submission_queued = Rc::clone(&submission_queued);
        key_controller.connect_key_released(move |_controller, key, code, _modifiers| {
            keys_down.borrow_mut().remove(&code);
            let was_submit = submit_keys_down.borrow_mut().remove(&code);
            let phase = state.borrow().phase;
            let submission_succeeded = was_submit
                && !submission_queued.get()
                && key_release_control(key, phase)
                    .is_some_and(|control| controls.send(Input::Control { control }).is_ok());
            if submission_succeeded {
                submission_queued.set(true);
            }
            let input_held =
                keyboard_input_held(!keys_down.borrow().is_empty(), modifiers_down.get());
            let desired = keyboard_mode_after_local_input(phase, input_held, keyboard_mode.get());
            if keyboard_mode.replace(desired) != desired {
                window.set_keyboard_mode(desired);
            }
        });
    }
    {
        let state = Rc::clone(&state);
        let window = window.clone();
        let keyboard_mode = Rc::clone(&keyboard_mode);
        let keys_down = Rc::clone(&keys_down);
        let modifiers_down = Rc::clone(&modifiers_down);
        key_controller.connect_modifiers(move |_controller, modifiers| {
            modifiers_down.set(modifiers);
            let input_held = keyboard_input_held(!keys_down.borrow().is_empty(), modifiers);
            let desired = keyboard_mode_after_local_input(
                state.borrow().phase,
                input_held,
                keyboard_mode.get(),
            );
            if keyboard_mode.replace(desired) != desired {
                window.set_keyboard_mode(desired);
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(key_controller);
    {
        let controls = controls.clone();
        window.connect_close_request(move |_window| {
            let _ = controls.send(Input::Control {
                control: Control::Cancel,
            });
            glib::Propagation::Stop
        });
    }

    let (key_probe_results, key_probe_updates) = mpsc::channel();
    {
        let state = Rc::clone(&state);
        let window = window.clone();
        let scaled_widgets = scaled_widgets.clone();
        let title = title.clone();
        let elapsed = elapsed.clone();
        let detail = detail.clone();
        let separator = separator.clone();
        let escape = escape.clone();
        let waveform = waveform.clone();
        let dot = dot.clone();
        let main_loop = main_loop.clone();
        let keyboard_mode = Rc::clone(&keyboard_mode);
        let keys_down = Rc::clone(&keys_down);
        let modifiers_down = Rc::clone(&modifiers_down);
        let key_probe_results = key_probe_results.clone();
        let mut key_probe = TerminalKeyProbe::new(Instant::now());
        let mut keyboard_handoff = KeyboardDisableHandoff::default();
        let mut pending_keyboard_releases = Vec::new();
        glib::timeout_add_local(FRAME_INTERVAL, move || {
            let mut disconnected = false;
            loop {
                match events.try_recv() {
                    Ok(event) => {
                        apply_event_and_queue_keyboard_release(
                            &state,
                            event,
                            &mut pending_keyboard_releases,
                        );
                    }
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
                let _ = state.apply(OverlayEvent::Session(Event::Error {
                    message: "The dictation session stopped unexpectedly".into(),
                }));
            }
            state.frame = state.frame.wrapping_add(1);
            while let Ok(theme) = theme_updates.try_recv() {
                if theme != state.theme {
                    state.theme = theme;
                    apply_css(&provider, &state.theme);
                    scaled_widgets.apply(&state.theme);
                }
            }
            let phase = state.phase;
            let input_level = state.input_level;
            let animation_ms = state.theme.animation_ms;
            state.waveform.tick(phase, input_level, animation_ms);

            title.set_text(&state.title);
            elapsed.set_text(&format_elapsed(state.recording_ms));
            detail.set_text(&state.detail);
            let accepts_escape = matches!(
                state.phase,
                OverlayPhase::Starting | OverlayPhase::Listening
            );
            let terminal = !accepts_escape;
            while let Ok(result) = key_probe_updates.try_recv() {
                match result {
                    Ok(key_down) => key_probe.mark_success(key_down, Instant::now()),
                    Err(error) => {
                        if key_probe.mark_failed(Instant::now()) {
                            eprintln!("could not verify Hyprland key state; retrying: {error:#}");
                        }
                    }
                }
            }
            if key_probe.should_start(terminal, Instant::now()) {
                let probe_config = delivery_config.clone();
                let results = key_probe_results.clone();
                match thread::Builder::new()
                    .name("dictation-key-state".into())
                    .spawn(move || {
                        let _ = results.send(delivery::any_key_pressed(&probe_config));
                    }) {
                    Ok(_) => key_probe.mark_started(),
                    Err(error) => {
                        if key_probe.mark_failed(Instant::now()) {
                            eprintln!(
                                "could not start the Hyprland key-state probe; retrying: {error}"
                            );
                        }
                    }
                }
            }
            let local_input_held =
                keyboard_input_held(!keys_down.borrow().is_empty(), modifiers_down.get());
            let terminal_handoff_blocked = key_probe.blocks_handoff(terminal);
            let desired_keyboard_mode =
                keyboard_mode_for_handoff(state.phase, local_input_held, terminal_handoff_blocked);
            let previous_keyboard_mode = keyboard_mode.replace(desired_keyboard_mode);
            keyboard_handoff.observe_mode(
                previous_keyboard_mode,
                desired_keyboard_mode,
                state.frame,
            );
            if previous_keyboard_mode != desired_keyboard_mode {
                window.set_keyboard_mode(desired_keyboard_mode);
            }
            let keyboard_handoff_ready = keyboard_handoff.ready(desired_keyboard_mode, state.frame);
            escape.set_visible(accepts_escape);
            separator.set_visible(escape.is_visible());
            acknowledge_keyboard_releases(
                &mut pending_keyboard_releases,
                keyboard_handoff_ready,
                &controls,
            );
            waveform.queue_draw();
            dot.queue_draw();

            if state
                .close_at
                .is_some_and(|deadline| Instant::now() >= deadline)
                && keyboard_handoff_ready
            {
                window.set_visible(false);
                main_loop.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    window.present();
    main_loop.run();
    Ok(())
}

fn apply_css(provider: &gtk::CssProvider, theme: &Theme) {
    provider.load_from_string(&theme.css());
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
        assert_eq!(
            Geometry::for_scale(1.5),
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
    fn every_phase_has_explicit_text_and_elapsed_time_is_tabular() {
        assert_eq!(OverlayPhase::Listening.title(), "Listening");
        assert_eq!(OverlayPhase::Transcribing.title(), "Transcribing");
        assert_eq!(OverlayPhase::Completed.title(), "Pasted");
        assert_eq!(OverlayPhase::Error.title(), "Couldn’t transcribe");
        assert_eq!(format_elapsed(0), "00:00");
        assert_eq!(format_elapsed(65_432), "01:05");
    }

    #[test]
    fn a_release_request_moves_to_transcribing_and_returns_its_id() {
        let mut state = ViewState::new(Theme::default());
        state.apply(OverlayEvent::Session(Event::Listening {
            recording_ms: 10,
            input_level: 400,
            message: None,
        }));

        assert_eq!(
            state.apply(OverlayEvent::ReleaseKeyboard { id: 7 }),
            Some(7)
        );
        assert_eq!(state.phase, OverlayPhase::Transcribing);
        assert_eq!(state.input_level, 0);
    }

    #[test]
    fn enter_submits_on_release_only_while_listening_and_escape_cancels() {
        for key in [gdk::Key::Return, gdk::Key::KP_Enter, gdk::Key::ISO_Enter] {
            assert_eq!(
                key_press_action(key, OverlayPhase::Listening),
                KeyPressAction::Consume
            );
            assert_eq!(
                key_release_control(key, OverlayPhase::Listening),
                Some(Control::Stop)
            );
            assert_eq!(
                key_press_action(key, OverlayPhase::Starting),
                KeyPressAction::Proceed
            );
            assert_eq!(key_release_control(key, OverlayPhase::Starting), None);
            assert_eq!(
                key_press_action(key, OverlayPhase::Transcribing),
                KeyPressAction::Proceed
            );
            assert_eq!(key_release_control(key, OverlayPhase::Transcribing), None);
        }
        assert_eq!(
            key_press_action(gdk::Key::Escape, OverlayPhase::Starting),
            KeyPressAction::Send(Control::Cancel)
        );
        assert_eq!(
            key_press_action(gdk::Key::Escape, OverlayPhase::Listening),
            KeyPressAction::Send(Control::Cancel)
        );
    }

    #[test]
    fn listening_keyboard_focus_can_be_released_by_clicking_another_window() {
        assert_eq!(initial_keyboard_mode(), KeyboardMode::OnDemand);
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Starting, false),
            KeyboardMode::OnDemand
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Listening, false),
            KeyboardMode::OnDemand
        );
    }

    #[test]
    fn held_keyboard_input_guards_focus_across_terminal_transitions() {
        assert_eq!(
            key_press_action(gdk::Key::Return, OverlayPhase::Listening),
            KeyPressAction::Consume
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Listening, true),
            KeyboardMode::Exclusive
        );
        assert_eq!(
            key_release_control(gdk::Key::Return, OverlayPhase::Listening),
            Some(Control::Stop)
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Listening, true),
            KeyboardMode::Exclusive
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Transcribing, true),
            KeyboardMode::Exclusive
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Canceled, true),
            KeyboardMode::Exclusive
        );
        assert_eq!(
            keyboard_mode_for_state(OverlayPhase::Transcribing, false),
            KeyboardMode::None
        );
        assert_eq!(
            keyboard_mode_after_local_input(
                OverlayPhase::Transcribing,
                false,
                KeyboardMode::Exclusive,
            ),
            KeyboardMode::Exclusive,
            "the timer owns terminal handoff transitions"
        );
        assert!(!keyboard_input_held(false, gdk::ModifierType::empty()));
        assert!(keyboard_input_held(true, gdk::ModifierType::empty()));
        assert!(keyboard_input_held(false, gdk::ModifierType::ALT_MASK));
        for phase in [
            OverlayPhase::Transcribing,
            OverlayPhase::Completed,
            OverlayPhase::Error,
            OverlayPhase::Canceled,
        ] {
            assert_eq!(keyboard_mode_for_state(phase, false), KeyboardMode::None);
        }
    }

    #[test]
    fn unresolved_global_state_blocks_handoff_without_reclaiming_focus() {
        assert_eq!(
            keyboard_mode_for_handoff(OverlayPhase::Transcribing, false, true),
            KeyboardMode::OnDemand
        );
        assert_eq!(
            keyboard_mode_for_handoff(OverlayPhase::Transcribing, true, true),
            KeyboardMode::Exclusive
        );
        assert_eq!(
            keyboard_mode_for_handoff(OverlayPhase::Transcribing, false, false),
            KeyboardMode::None
        );
    }

    #[test]
    fn failed_and_key_down_probes_retry_until_a_clear_result() {
        let started = Instant::now();
        let mut probe = TerminalKeyProbe::new(started);

        assert!(probe.should_start(true, started));
        probe.mark_started();
        assert!(probe.blocks_handoff(true));
        assert!(probe.mark_failed(started));
        assert!(probe.blocks_handoff(true));
        assert!(!probe.should_start(true, started + KEY_PROBE_INTERVAL / 2));
        assert!(probe.should_start(true, started + KEY_PROBE_INTERVAL));

        probe.mark_started();
        assert!(!probe.mark_failed(started + KEY_PROBE_INTERVAL));
        assert!(!probe.should_start(true, started + KEY_PROBE_INTERVAL * 2));
        assert!(probe.should_start(true, started + KEY_PROBE_INTERVAL * 3));
        probe.mark_started();
        probe.mark_success(true, started + KEY_PROBE_INTERVAL * 3);
        assert!(probe.blocks_handoff(true));
        assert!(probe.should_start(true, started + KEY_PROBE_INTERVAL * 4));

        probe.mark_started();
        probe.mark_success(false, started + KEY_PROBE_INTERVAL * 4);
        assert!(!probe.blocks_handoff(true));
        assert!(!probe.should_start(true, started + KEY_PROBE_INTERVAL * 5));

        let mut persistently_failed = TerminalKeyProbe::new(started);
        for _ in 0..8 {
            persistently_failed.mark_started();
            persistently_failed.mark_failed(started);
        }
        assert_eq!(
            persistently_failed.next_at,
            started + KEY_PROBE_MAX_RETRY_INTERVAL
        );
    }

    #[test]
    fn keyboard_release_ack_waits_from_the_actual_disable_transition() {
        let (controls, released) = mpsc::channel();
        let mut pending = vec![3];
        let mut handoff = KeyboardDisableHandoff::default();

        for frame in 7..=11 {
            handoff.observe_mode(KeyboardMode::OnDemand, KeyboardMode::OnDemand, frame);
            acknowledge_keyboard_releases(
                &mut pending,
                handoff.ready(KeyboardMode::OnDemand, frame),
                &controls,
            );
        }
        assert_eq!(pending.len(), 1);
        assert!(released.try_recv().is_err());

        handoff.observe_mode(KeyboardMode::OnDemand, KeyboardMode::None, 12);
        acknowledge_keyboard_releases(
            &mut pending,
            handoff.ready(KeyboardMode::None, 12),
            &controls,
        );
        assert_eq!(pending.len(), 1);
        assert!(released.try_recv().is_err());

        handoff.observe_mode(KeyboardMode::None, KeyboardMode::None, 13);
        acknowledge_keyboard_releases(
            &mut pending,
            handoff.ready(KeyboardMode::None, 13),
            &controls,
        );
        assert_eq!(pending.len(), 1);

        handoff.observe_mode(KeyboardMode::None, KeyboardMode::None, 14);
        acknowledge_keyboard_releases(
            &mut pending,
            handoff.ready(KeyboardMode::None, 14),
            &controls,
        );
        assert!(pending.is_empty());
        assert!(matches!(
            released.try_recv(),
            Ok(Input::Response {
                id: 3,
                ok: true,
                ..
            })
        ));
    }

    #[test]
    fn a_release_request_drops_its_mutable_borrow_before_queueing() {
        let state = Rc::new(RefCell::new(ViewState::new(Theme::default())));
        let mut pending = Vec::new();

        apply_event_and_queue_keyboard_release(
            &state,
            OverlayEvent::ReleaseKeyboard { id: 1 },
            &mut pending,
        );

        assert_eq!(pending, [1]);
    }
}
