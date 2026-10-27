//! A panel in the top-right corner of a monitor: a column of cards on a
//! layer that never takes the keyboard and takes the pointer only over the
//! cards. It stays on a configured monitor or follows the focused one. Each
//! card minimizes to its header.
use crate::{
    hyprland,
    theme::{self, Theme},
};
use anyhow::{Context, Result};
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::Deserialize;
use std::{
    cell::RefCell,
    fs,
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

/// How often the focused monitor is checked.
const POLL: Duration = Duration::from_millis(250);
/// How often a panel's loop runs.
const TICK: Duration = Duration::from_millis(100);
/// A directory where panels save a picture of their cards, for tests and
/// for checking a panel's look when no screen shows it.
const SNAPSHOTS: &str = "MUXSCOPE_PANEL_SNAPSHOTS";
/// From the screen's edges and any bar to the cards.
const EDGE: f64 = 16.0;
/// Between cards.
const GAP: f64 = 10.0;
/// Transparent room around the cards for their shadows.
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

/// Connect GTK to the desktop, which must support layer-shell panels.
pub fn init() -> Result<()> {
    gtk::init().context("GTK could not connect to the Wayland display")?;
    anyhow::ensure!(
        gtk4_layer_shell::is_supported(),
        "This compositor does not support layer-shell panels"
    );
    Ok(())
}

/// Where a panel goes.
pub struct Options {
    /// Names the layer, and with a card's ID its minimized state.
    pub namespace: &'static str,
    pub level: Level,
    /// A connector name such as "DP-2"; the focused monitor otherwise.
    pub monitor: Option<String>,
    /// The cards' width, in Noctalia-scaled pixels, while not minimized.
    pub width: u32,
}

/// One card: a header that stays, and a body that minimizing hides.
pub struct Card {
    pub header: Header,
    pub body: gtk::Box,
    frame: gtk::Box,
    key: String,
}

impl Card {
    pub fn minimized(&self) -> bool {
        minimized(&self.key)
    }

    /// Empty the body for new content.
    pub fn clear(&self) {
        while let Some(child) = self.body.first_child() {
            self.body.remove(&child);
        }
    }
}

pub struct Panel {
    pub window: gtk::Window,
    pub cards: Vec<Card>,
    column: gtk::Box,
    namespace: &'static str,
    width: u32,
    monitors: Receiver<String>,
    monitor: Option<String>,
    /// The monitor the window was put on. Moving remaps the surface.
    placed: Option<String>,
    applied: Option<(Option<String>, u64, Vec<bool>)>,
    input: Vec<[i32; 4]>,
    snapshots: Option<(PathBuf, Instant)>,
}

impl Panel {
    pub fn new(options: Options) -> Result<Self> {
        let Options {
            namespace,
            level,
            monitor,
            width,
        } = options;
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
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_child(Some(&column));
        // On its monitor before it first appears, so starting never remaps.
        let placed = locate(monitor.as_deref())
            .ok()
            .filter(|name| match self::monitor(name) {
                Some(found) => {
                    window.set_monitor(Some(&found));
                    true
                }
                None => false,
            });
        let (sender, monitors) = mpsc::channel();
        {
            let placed = placed.clone();
            thread::Builder::new()
                .name("panel-placement".into())
                .spawn(move || follow(monitor, placed, sender))
                .context("could not start following the monitors")?;
        }
        Ok(Self {
            window,
            cards: Vec::new(),
            column,
            namespace,
            width,
            monitors,
            monitor: placed.clone(),
            placed,
            applied: None,
            input: Vec::new(),
            snapshots: std::env::var_os(SNAPSHOTS)
                .map(|directory| (PathBuf::from(directory), Instant::now())),
        })
    }

    /// Add a card below the others; `id` keeps its minimized state.
    pub fn add(&mut self, id: &str, icon: &str, title: &str) -> &Card {
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("panel-card");
        // A minimized card shrinks toward the right edge.
        frame.set_halign(gtk::Align::End);
        let header = Header::new(icon, title);
        let key = minimized_key(self.namespace, id);
        {
            let key = key.clone();
            header.toggle.connect_clicked(move |_| {
                if let Err(error) = set_minimized(&key, !minimized(&key)) {
                    eprintln!("{key}: {error:#}");
                }
            });
        }
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.add_css_class("panel-body");
        frame.append(&header.row);
        frame.append(&body);
        self.column.append(&frame);
        self.cards.push(Card {
            header,
            body,
            frame,
            key,
        });
        self.cards.last().expect("a card was just added")
    }

    /// Follow the theme's scale, the monitor, and each card's minimized
    /// state, and keep the pointer only over the cards.
    fn tick(&mut self, theme: &Theme) {
        while let Ok(monitor) = self.monitors.try_recv() {
            self.monitor = Some(monitor);
        }
        let minimized: Vec<bool> = self.cards.iter().map(Card::minimized).collect();
        let applied = (self.monitor.clone(), theme.scale.to_bits(), minimized);
        if self.applied.as_ref() != Some(&applied) {
            let width = (f64::from(self.width) * theme.scale).round() as i32;
            for (card, minimized) in self.cards.iter().zip(&applied.2) {
                card.body.set_visible(!minimized);
                card.header.show_minimized(*minimized);
                card.frame
                    .set_size_request(if *minimized { -1 } else { width }, -1);
            }
            let room = theme.px(ROOM).round() as i32;
            self.column.set_spacing(theme.px(GAP).round() as i32);
            for set in [
                gtk::Widget::set_margin_top,
                gtk::Widget::set_margin_bottom,
                gtk::Widget::set_margin_start,
                gtk::Widget::set_margin_end,
            ] {
                set(self.column.upcast_ref(), room);
            }
            let edge = (theme.px(EDGE).round() as i32 - room).max(0);
            self.window.set_margin(Edge::Top, edge);
            self.window.set_margin(Edge::Right, edge);
            if let Some(name) = &self.monitor
                && self.placed.as_ref() != Some(name)
                && let Some(monitor) = monitor(name)
            {
                self.window.set_monitor(Some(&monitor));
                self.placed = Some(name.clone());
            }
            self.applied = Some(applied);
        }
        self.limit_pointer();
        if let Some((directory, last)) = &mut self.snapshots
            && last.elapsed() >= Duration::from_millis(500)
        {
            *last = Instant::now();
            let path = directory.join(format!("{}.png", self.namespace));
            if let Err(error) = snapshot(&self.window, &self.column, &path) {
                eprintln!("{}: snapshot: {error:#}", self.namespace);
            }
        }
    }

    /// The room around and between the cards lets clicks through.
    fn limit_pointer(&mut self) {
        let Some(surface) = self.window.surface() else {
            return;
        };
        let areas: Vec<[i32; 4]> = self
            .cards
            .iter()
            .filter_map(|card| card.frame.compute_bounds(&self.window))
            .map(|bounds| {
                [
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round() as i32,
                    bounds.height().round() as i32,
                ]
            })
            .collect();
        if self.input != areas {
            let rectangles: Vec<_> = areas
                .iter()
                .map(|[x, y, width, height]| cairo::RectangleInt::new(*x, *y, *width, *height))
                .collect();
            surface.set_input_region(Some(&cairo::Region::create_rectangles(&rectangles)));
            self.input = areas;
        }
    }
}

/// The cards as the screen would show them, saved as a PNG.
fn snapshot(window: &gtk::Window, column: &gtk::Box, path: &Path) -> Result<()> {
    let (width, height) = (column.width(), column.height());
    if width <= 0 || height <= 0 {
        return Ok(());
    }
    let paintable = gtk::WidgetPaintable::new(Some(column));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    // Nothing yet before the first frame.
    let Some(node) = snapshot.to_node() else {
        return Ok(());
    };
    let renderer = window.renderer().context("the panel has no renderer")?;
    let partial = path.with_extension("png.partial");
    renderer
        .render_texture(&node, None)
        .save_to_png(&partial)
        .context("could not save the picture")?;
    fs::rename(partial, path)?;
    Ok(())
}

/// Run a panel until `tick` ends it: `Ok(false)` quietly, an error with
/// that error. Every tick follows Noctalia's theme, styled with the shared
/// rules and then `css`, and places the panel; `tick` updates its cards.
pub fn run(
    mut panel: Panel,
    css: &'static str,
    mut tick: impl FnMut(&mut Panel, &Theme) -> Result<bool> + 'static,
) -> Result<()> {
    let (colors, settings) = theme::noctalia_files();
    let (themes, _watch) = theme::watch(colors, settings)?;
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().context("no Wayland display is available")?,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let mut current = Theme::default();
    provider.load_from_string(&(self::css(&current) + css));
    let main_loop = glib::MainLoop::new(None, false);
    let failure = Rc::new(RefCell::new(None));
    let window = panel.window.clone();
    {
        let (main_loop, failure) = (main_loop.clone(), failure.clone());
        glib::timeout_add_local(TICK, move || {
            while let Ok(theme) = themes.try_recv() {
                provider.load_from_string(&(self::css(&theme) + css));
                current = theme;
            }
            match tick(&mut panel, &current) {
                Ok(true) => {
                    panel.tick(&current);
                    glib::ControlFlow::Continue
                }
                ended => {
                    *failure.borrow_mut() = ended.err();
                    main_loop.quit();
                    glib::ControlFlow::Break
                }
            }
        });
    }
    window.present();
    main_loop.run();
    match failure.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn monitor(name: &str) -> Option<gdk::Monitor> {
    let monitors = gdk::Display::default()?.monitors();
    (0..monitors.n_items())
        .filter_map(|index| monitors.item(index)?.downcast::<gdk::Monitor>().ok())
        .find(|monitor| monitor.connector().as_deref() == Some(name))
}

fn follow(configured: Option<String>, placed: Option<String>, monitors: Sender<String>) {
    let mut last = placed;
    loop {
        if let Ok(monitor) = locate(configured.as_deref())
            && last.as_ref() != Some(&monitor)
        {
            if monitors.send(monitor.clone()).is_err() {
                return;
            }
            last = Some(monitor);
        }
        thread::sleep(POLL);
    }
}

/// The configured monitor while it is connected, else the focused one.
fn locate(configured: Option<&str>) -> Result<String> {
    let monitors: Vec<hyprland::Monitor> = hyprland::query("monitors")?;
    configured
        .and_then(|name| monitors.iter().find(|monitor| monitor.name == name))
        .or_else(|| monitors.iter().find(|monitor| monitor.focused))
        .map(|monitor| monitor.name.clone())
        .context("No monitor has focus")
}

/// A card is minimized while this file's key exists, so a keybinding's
/// command can flip it as well as the card's own button.
pub fn minimized_key(namespace: &str, id: &str) -> String {
    format!("{namespace}.{id}")
}

fn minimized_file(key: &str) -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("muxscope/panels")
        .join(format!("{key}.minimized"))
}

pub fn minimized(key: &str) -> bool {
    minimized_file(key).exists()
}

pub fn set_minimized(key: &str, minimized: bool) -> Result<()> {
    let file = minimized_file(key);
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

/// A card's header: an icon, its title, a one-line summary, and the button
/// that minimizes the card to this header or restores it.
pub struct Header {
    pub row: gtk::Box,
    pub icon: gtk::Label,
    pub title: gtk::Label,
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
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_max_width_chars(24);
        let summary = gtk::Label::new(None);
        summary.add_css_class("panel-summary");
        summary.set_hexpand(true);
        summary.set_xalign(1.0);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        // A layer surface takes its content's natural width; a long summary
        // must not widen the panel.
        summary.set_max_width_chars(40);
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
            icon,
            title,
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

/// A label that takes a row's spare width and ellipsizes there. Its natural
/// width stays small, so a long text never widens the panel past its width.
pub fn fill(label: &gtk::Label) {
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(1);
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
        let key = minimized_key(&format!("muxscope-test-{}", std::process::id()), "agents");
        assert!(!minimized(&key));
        set_minimized(&key, true).unwrap();
        assert!(minimized(&key));
        set_minimized(&key, false).unwrap();
        set_minimized(&key, false).unwrap();
        assert!(!minimized(&key));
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
