//! The dictation card on Hyprland: the state's title and time in the header,
//! and the waveform, moved each frame while the card shows.
use crate::dictation::{self, Reading, Waveform};
use anyhow::Result;
use gtk::{cairo, glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::{
    panel::{self, Card},
    theme::Theme,
};
use muxscope_protocol::Dictation;
use muxscope_ui_common::icons::IconSet;
use std::{
    cell::{Cell, RefCell},
    f64::consts::{FRAC_PI_2, PI},
    rc::Rc,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

const FRAME: Duration = Duration::from_millis(33);
/// The waveform's height before Noctalia's scale.
const WAVEFORM_HEIGHT: f64 = 44.0;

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
        // Where the transcript went, or why it did not, is read whole.
        detail.set_wrap(true);
        detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        detail.set_lines(3);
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
            feed: dictation::feed()?,
            view,
            waveform,
            detail,
            microphone: icons.get(dictation::ICON).into(),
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
        let shown = dictation::shows(&view.reading);
        if shown {
            if let Some(state) = &view.reading.state {
                card.header.icon.set_text(&self.microphone);
                card.header.title.set_text(dictation::title(state));
                card.header.summary.set_text(&match state {
                    Dictation::Listening { recording_ms, .. } => dictation::elapsed(*recording_ms),
                    _ => String::new(),
                });
                self.detail.set_text(&dictation::detail(state));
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
            if !dictation::shows(&view.reading) {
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
