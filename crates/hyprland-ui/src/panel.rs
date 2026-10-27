//! A panel in the top-right corner of a monitor: a layer-shell card that
//! never takes the keyboard and takes the pointer only over the card. It
//! stays on a configured monitor or follows the focused one, and can stack
//! below another panel. Minimizing keeps only its header.
use crate::{hyprland, theme::Theme};
use anyhow::{Context, Result};
use gtk::{cairo, gdk, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::Deserialize;
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

/// How often the monitor and the panel above are checked.
const POLL: Duration = Duration::from_millis(250);
/// From the screen's edges and any bar to the card.
const EDGE: f64 = 16.0;
/// Between stacked cards.
const GAP: f64 = 10.0;
/// Transparent room around the card for its shadow.
const ROOM: f64 = 14.0;

/// The layer-shell layer: `top` stays under fullscreen windows, `overlay`
/// above everything.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Top,
    Overlay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Spot {
    monitor: String,
    /// The bottom of the panel above, from the top of the monitor's free area.
    below: Option<i32>,
}

pub struct Panel {
    pub window: gtk::Window,
    /// Holds the panel's content.
    pub card: gtk::Box,
    spots: Receiver<Spot>,
    spot: Option<Spot>,
    applied: Option<(Option<Spot>, u64)>,
    input: Option<[i32; 4]>,
}

impl Panel {
    /// `namespace` names the layer, so another panel can stack below it.
    pub fn new(
        namespace: &str,
        level: Level,
        monitor: Option<String>,
        below: Option<String>,
    ) -> Result<Self> {
        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .build();
        window.add_css_class("muxscope-panel");
        window.init_layer_shell();
        window.set_namespace(Some(namespace));
        window.set_layer(match level {
            Level::Top => Layer::Top,
            Level::Overlay => Layer::Overlay,
        });
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(0);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Right, true);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("panel-card");
        window.set_child(Some(&card));
        let (sender, spots) = mpsc::channel();
        thread::Builder::new()
            .name("panel-placement".into())
            .spawn(move || follow(monitor, below, sender))
            .context("could not start following the monitors")?;
        Ok(Self {
            window,
            card,
            spots,
            spot: None,
            applied: None,
            input: None,
        })
    }

    /// Follow the theme's scale, the monitor, and the panel above, and keep
    /// the pointer only over the card. Call it on each tick of the loop.
    pub fn tick(&mut self, theme: &Theme) {
        while let Ok(spot) = self.spots.try_recv() {
            self.spot = Some(spot);
        }
        let applied = (self.spot.clone(), theme.scale.to_bits());
        if self.applied.as_ref() != Some(&applied) {
            let previous = self.applied.take().and_then(|(spot, _)| spot);
            let room = theme.px(ROOM).round() as i32;
            for set in [
                gtk::Widget::set_margin_top,
                gtk::Widget::set_margin_bottom,
                gtk::Widget::set_margin_start,
                gtk::Widget::set_margin_end,
            ] {
                set(self.card.upcast_ref(), room);
            }
            let edge = theme.px(EDGE).round() as i32 - room;
            let gap = theme.px(GAP).round() as i32;
            let top = self
                .spot
                .as_ref()
                .and_then(|spot| spot.below)
                .map_or(edge, |bottom| bottom - 2 * room + gap);
            self.window.set_margin(Edge::Top, top.max(0));
            self.window.set_margin(Edge::Right, edge.max(0));
            if let Some(spot) = &self.spot
                && previous
                    .as_ref()
                    .is_none_or(|old| old.monitor != spot.monitor)
                && let Some(monitor) = monitor(&spot.monitor)
            {
                self.window.set_monitor(Some(&monitor));
            }
            self.applied = Some(applied);
        }
        self.limit_pointer();
    }

    /// The transparent room around the card lets clicks through.
    fn limit_pointer(&mut self) {
        let (Some(surface), Some(bounds)) = (
            self.window.surface(),
            self.card.compute_bounds(&self.window),
        ) else {
            return;
        };
        let area = [
            bounds.x().round() as i32,
            bounds.y().round() as i32,
            bounds.width().round() as i32,
            bounds.height().round() as i32,
        ];
        if self.input != Some(area) {
            let [x, y, width, height] = area;
            surface.set_input_region(Some(&cairo::Region::create_rectangle(
                &cairo::RectangleInt::new(x, y, width, height),
            )));
            self.input = Some(area);
        }
    }
}

fn monitor(name: &str) -> Option<gdk::Monitor> {
    let monitors = gdk::Display::default()?.monitors();
    (0..monitors.n_items())
        .filter_map(|index| monitors.item(index)?.downcast::<gdk::Monitor>().ok())
        .find(|monitor| monitor.connector().as_deref() == Some(name))
}

fn follow(configured: Option<String>, below: Option<String>, spots: Sender<Spot>) {
    let mut last = None;
    loop {
        if let Ok(spot) = locate(configured.as_deref(), below.as_deref())
            && last.as_ref() != Some(&spot)
        {
            if spots.send(spot.clone()).is_err() {
                return;
            }
            last = Some(spot);
        }
        thread::sleep(POLL);
    }
}

/// The configured monitor while it is connected, else the focused one.
fn locate(configured: Option<&str>, below: Option<&str>) -> Result<Spot> {
    let monitors: Vec<hyprland::Monitor> = hyprland::query("monitors")?;
    let monitor = configured
        .and_then(|name| monitors.iter().find(|monitor| monitor.name == name))
        .or_else(|| monitors.iter().find(|monitor| monitor.focused))
        .context("No monitor has focus")?;
    let below = match below {
        Some(namespace) => hyprland::layers()?
            .get(&monitor.name)
            .and_then(|layers| {
                layers
                    .iter()
                    .filter(|layer| layer.namespace == namespace)
                    .map(|layer| layer.y + layer.h)
                    .max()
            })
            .map(|bottom| bottom - monitor.y - monitor.reserved[1]),
        None => None,
    };
    Ok(Spot {
        monitor: monitor.name.clone(),
        below,
    })
}

/// A panel is minimized while this file exists, so a keybinding's command
/// can flip it as well as the panel's own button.
fn minimized_file(namespace: &str) -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("muxscope/panels")
        .join(format!("{namespace}.minimized"))
}

pub fn minimized(namespace: &str) -> bool {
    minimized_file(namespace).exists()
}

pub fn set_minimized(namespace: &str, minimized: bool) -> Result<()> {
    let file = minimized_file(namespace);
    if minimized {
        if let Some(directory) = file.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        fs::write(&file, "")?;
    } else if let Err(error) = fs::remove_file(&file)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}

/// A panel's header: an icon, its title, a one-line summary, and the button
/// that minimizes the panel to this header or restores it.
pub struct Header {
    pub row: gtk::Box,
    pub summary: gtk::Label,
    pub toggle: gtk::Button,
}

impl Header {
    pub fn new(icon: &str, title: &str) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("panel-header");
        let icon = gtk::Label::new(Some(icon));
        icon.add_css_class("panel-icon");
        let title = gtk::Label::new(Some(title));
        title.add_css_class("panel-title");
        let summary = gtk::Label::new(None);
        summary.add_css_class("panel-summary");
        summary.set_hexpand(true);
        summary.set_xalign(1.0);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let toggle = gtk::Button::with_label("−");
        toggle.add_css_class("panel-button");
        toggle.set_focusable(false);
        toggle.set_focus_on_click(false);
        row.append(&icon);
        row.append(&title);
        row.append(&summary);
        row.append(&toggle);
        Self {
            row,
            summary,
            toggle,
        }
    }

    pub fn show_minimized(&self, minimized: bool) {
        self.toggle.set_label(if minimized { "+" } else { "−" });
        self.toggle
            .set_tooltip_text(Some(if minimized { "Restore" } else { "Minimize" }));
    }
}

/// The look every panel shares; each adds its own rules after it.
pub fn css(theme: &Theme) -> String {
    format!(
        "
        window.muxscope-panel {{
            background: transparent;
            color: {on_surface};
        }}
        .panel-card {{
            background-color: {surface};
            border: {border}px solid {outline};
            border-radius: {radius}px;
            padding: {padding_vertical}px {padding_horizontal}px;
            {shadow}
        }}
        .panel-icon {{
            color: {primary};
            font-size: {title}px;
        }}
        .panel-title {{
            color: {on_surface};
            font-size: {title}px;
            font-weight: 600;
        }}
        .panel-summary {{
            color: {on_surface_variant};
            font-size: {small}px;
        }}
        .panel-button {{
            background: none;
            border: none;
            box-shadow: none;
            min-height: 0;
            min-width: 0;
            padding: 0 {button}px;
            border-radius: {button}px;
            color: {on_surface_variant};
            font-size: {title}px;
            font-weight: 600;
        }}
        .panel-button:hover {{
            background-color: {surface_variant};
            color: {primary};
        }}
        .panel-body {{
            margin-top: {body}px;
        }}
        .panel-row {{
            padding: {row_vertical}px {row_horizontal}px;
            border-radius: {button}px;
            font-size: {text}px;
        }}
        .panel-link:hover {{
            background-color: {surface_variant};
        }}
        .panel-muted {{
            color: {on_surface_variant};
            font-size: {small}px;
        }}
        .panel-error {{
            color: {error};
            font-size: {small}px;
        }}
        ",
        on_surface = theme.on_surface.css(),
        on_surface_variant = theme.on_surface_variant.css(),
        surface = theme.surface.css(),
        surface_variant = theme.surface_variant.css(),
        outline = theme.outline.css(),
        primary = theme.primary.css(),
        error = theme.error.css(),
        shadow = theme.shadow_css(),
        border = theme.px(1.5),
        radius = theme.radius * 0.7,
        padding_vertical = theme.px(10.0),
        padding_horizontal = theme.px(12.0),
        button = theme.px(6.0),
        body = theme.px(8.0),
        row_vertical = theme.px(4.0),
        row_horizontal = theme.px(6.0),
        title = theme.px(13.5),
        text = theme.px(13.0),
        small = theme.px(12.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimizing_is_a_file_a_command_can_flip() {
        let namespace = format!("muxscope-test-{}", std::process::id());
        assert!(!minimized(&namespace));
        set_minimized(&namespace, true).unwrap();
        assert!(minimized(&namespace));
        set_minimized(&namespace, false).unwrap();
        set_minimized(&namespace, false).unwrap();
        assert!(!minimized(&namespace));
    }

    #[test]
    fn the_css_follows_the_theme() {
        let theme = Theme {
            scale: 2.0,
            shadows: false,
            ..Theme::default()
        };
        let css = css(&theme);
        assert!(css.contains("font-size: 27px"));
        assert!(!css.contains("alpha("));
    }
}
