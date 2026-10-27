//! A panel of cards in the top-right corner of a monitor. Each card is its
//! own layer that never takes the keyboard and takes the pointer only over
//! the card. Dragged by its header, a card stays where it is dropped, across
//! restarts; the others stack down from the corner. They stay on a
//! configured monitor or follow the focused one. Each card minimizes to its
//! header.
use crate::{
    hyprland,
    theme::{self, Theme},
};
use anyhow::{Context, Result};
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::{Deserialize, Serialize};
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
/// A directory where panels save a picture of each card, for tests and for
/// checking a panel's look when no screen shows it.
const SNAPSHOTS: &str = "MUXSCOPE_PANEL_SNAPSHOTS";
/// From the screen's edges and any bar to the cards.
const EDGE: f64 = 16.0;
/// Between stacked cards.
const GAP: f64 = 10.0;
/// Transparent room around a card for its shadow.
const ROOM: f64 = 14.0;
/// How far the pointer moves before a press on a header becomes a drag.
const THRESHOLD: f64 = 4.0;

/// The layer-shell layer: `top` stays under fullscreen windows, `overlay`
/// above everything.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Top,
    Overlay,
}

/// Connect GTK to the desktop, which must support layer-shell panels. Call
/// it before starting any thread: a process started before the desktop, such
/// as a plugin of a worker that started with the session, has no Wayland
/// display or a stale one, and takes the live Hyprland desktop's.
pub fn init() -> Result<()> {
    if !display_live()
        && let Ok(display) = hyprland::display()
    {
        // SAFETY: no other thread exists yet to read the environment.
        unsafe { std::env::set_var("WAYLAND_DISPLAY", display) };
    }
    gtk::init().context("GTK could not connect to the Wayland display")?;
    anyhow::ensure!(
        gtk4_layer_shell::is_supported(),
        "This compositor does not support layer-shell panels"
    );
    Ok(())
}

/// Where a panel goes.
pub struct Options {
    /// Names the layers, and with a card's ID its minimized state and place.
    pub namespace: &'static str,
    pub level: Level,
    /// A connector name such as "DP-2"; the focused monitor otherwise.
    pub monitor: Option<String>,
    /// The cards' width, in Noctalia-scaled pixels, while not minimized.
    pub width: u32,
    /// How opaque the cards' background is, from 0 to 1; their text stays
    /// solid.
    pub opacity: f64,
    /// The rows' text size, in Noctalia-scaled pixels; titles are half a pixel
    /// larger and notes a pixel smaller.
    pub font_size: f64,
}

/// Where a card's layer sits: its distance from the top-right corner of the
/// monitor's free area, beside any bar, in logical pixels.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Position {
    pub right: i32,
    pub top: i32,
}

impl Position {
    /// Kept on a free area of `width` by `height` for a layer of `size`.
    fn within(self, (width, height): (i32, i32), size: (i32, i32)) -> Self {
        Self {
            right: self.right.clamp(0, (width - size.0).max(0)),
            top: self.top.clamp(0, (height - size.1).max(0)),
        }
    }

    /// Moved as far as the pointer went from `from` to `to`.
    fn dragged(self, from: (f64, f64), to: (f64, f64)) -> Self {
        Self {
            right: self.right - (to.0 - from.0).round() as i32,
            top: self.top + (to.1 - from.1).round() as i32,
        }
    }
}

/// The monitor the cards are on, and its area free of bars.
#[derive(Clone, Debug, PartialEq)]
struct Screen {
    name: String,
    reserved: [i32; 4],
}

/// What a card's layout and its drag share.
#[derive(Default)]
struct Place {
    /// Where the layer is now.
    shown: Position,
    /// The free area of the monitor, once known.
    area: Option<(i32, i32)>,
    /// From where the pointer and the card started, while dragging.
    drag: Option<((f64, f64), Position)>,
}

/// One card, on its own layer: a header that stays, and a body that
/// minimizing hides.
pub struct Card {
    pub header: Header,
    pub body: gtk::Box,
    window: gtk::Window,
    frame: gtk::Box,
    id: String,
    key: String,
    place: Rc<RefCell<Place>>,
    /// The monitor the layer was put on. Moving remaps the surface.
    placed: Option<String>,
    applied: Option<(u64, bool)>,
    input: Option<[i32; 4]>,
    hidden: bool,
}

impl Card {
    /// Show or hide the whole card; the cards below take a hidden one's place.
    pub fn set_hidden(&mut self, hidden: bool) {
        if self.hidden != hidden {
            self.hidden = hidden;
            self.window.set_visible(!hidden);
            self.input = None;
        }
    }

    pub fn minimized(&self) -> bool {
        minimized(&self.key)
    }

    /// Empty the body for new content.
    pub fn clear(&self) {
        while let Some(child) = self.body.first_child() {
            self.body.remove(&child);
        }
    }

    /// The layer's natural size, the card with the room around it, in
    /// logical pixels.
    fn size(&self) -> (i32, i32) {
        let (_, width, _, _) = self.frame.measure(gtk::Orientation::Horizontal, -1);
        let (_, height, _, _) = self.frame.measure(gtk::Orientation::Vertical, width);
        (width, height)
    }

    fn show_at(&self, position: Position) {
        self.window.set_margin(Edge::Right, position.right);
        self.window.set_margin(Edge::Top, position.top);
        self.place.borrow_mut().shown = position;
    }

    /// The room around the card lets clicks through.
    fn limit_pointer(&mut self) {
        let Some(surface) = self.window.surface() else {
            return;
        };
        let Some(bounds) = self.frame.compute_bounds(&self.window) else {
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

pub struct Panel {
    pub cards: Vec<Card>,
    namespace: &'static str,
    level: Level,
    width: u32,
    opacity: f64,
    font_size: f64,
    screens: Receiver<Screen>,
    screen: Option<Screen>,
    snapshots: Option<(PathBuf, Instant)>,
}

impl Panel {
    pub fn new(options: Options) -> Result<Self> {
        let Options {
            namespace,
            level,
            monitor,
            width,
            opacity,
            font_size,
        } = options;
        // Known before the first card appears, so starting never remaps.
        let screen = locate(monitor.as_deref()).ok();
        let (sender, screens) = mpsc::channel();
        {
            let screen = screen.clone();
            thread::Builder::new()
                .name("panel-placement".into())
                .spawn(move || follow(monitor, screen, sender))
                .context("could not start following the monitors")?;
        }
        Ok(Self {
            cards: Vec::new(),
            namespace,
            level,
            width,
            opacity,
            font_size,
            screens,
            screen,
            snapshots: std::env::var_os(SNAPSHOTS)
                .map(|directory| (PathBuf::from(directory), Instant::now())),
        })
    }

    /// Add a card below the others; `id` keeps its minimized state and the
    /// place it is dragged to.
    pub fn add(&mut self, id: &str, icon: &str, title: &str) -> &Card {
        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .build();
        window.add_css_class("muxscope-panel");
        window.init_layer_shell();
        window.set_namespace(Some(self.namespace));
        window.set_layer(match self.level {
            Level::Top => Layer::Top,
            Level::Overlay => Layer::Overlay,
        });
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(0);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Right, true);
        let placed = self.screen.as_ref().and_then(|screen| {
            let found = monitor(&screen.name)?;
            window.set_monitor(Some(&found));
            Some(screen.name.clone())
        });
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
        window.set_child(Some(&frame));
        let place = Rc::new(RefCell::new(Place::default()));
        drag(&window, &header, &key, &place);
        self.cards.push(Card {
            header,
            body,
            window,
            frame,
            id: id.to_owned(),
            key,
            place,
            placed,
            applied: None,
            input: None,
            hidden: false,
        });
        self.cards.last().expect("a card was just added")
    }

    /// Follow the theme's scale, the monitor, and each card's minimized
    /// state and place, and keep the pointer only over the cards.
    fn tick(&mut self, theme: &Theme) {
        while let Ok(screen) = self.screens.try_recv() {
            self.screen = Some(screen);
        }
        let target = self
            .screen
            .as_ref()
            .and_then(|screen| Some((screen, monitor(&screen.name)?)));
        let area = target.as_ref().map(|(screen, monitor)| {
            let geometry = monitor.geometry();
            let [left, top, right, bottom] = screen.reserved;
            (
                geometry.width() - left - right,
                geometry.height() - top - bottom,
            )
        });
        let width = (f64::from(self.width) * theme.scale).round() as i32;
        let room = theme.px(ROOM).round() as i32;
        let edge = (theme.px(EDGE).round() as i32 - room).max(0);
        let gap = theme.px(GAP).round() as i32;
        let mut stacked = edge;
        for card in self.cards.iter_mut().filter(|card| !card.hidden) {
            let minimized = card.minimized();
            let applied = (theme.scale.to_bits(), minimized);
            if card.applied != Some(applied) {
                card.body.set_visible(!minimized);
                card.header.show_minimized(minimized);
                card.frame
                    .set_size_request(if minimized { -1 } else { width }, -1);
                for set in [
                    gtk::Widget::set_margin_top,
                    gtk::Widget::set_margin_bottom,
                    gtk::Widget::set_margin_start,
                    gtk::Widget::set_margin_end,
                ] {
                    set(card.frame.upcast_ref(), room);
                }
                card.applied = Some(applied);
            }
            if let Some((screen, found)) = &target
                && card.placed.as_ref() != Some(&screen.name)
            {
                card.window.set_monitor(Some(found));
                card.placed = Some(screen.name.clone());
            }
            let size = card.size();
            let dragging = {
                let mut place = card.place.borrow_mut();
                place.area = area;
                place.drag.is_some()
            };
            if dragging {
                continue;
            }
            let position = match position(&card.key) {
                Some(saved) => saved,
                None => {
                    let position = Position {
                        right: edge,
                        top: stacked,
                    };
                    stacked += size.1 - 2 * room + gap;
                    position
                }
            };
            let position = area.map_or(position, |area| position.within(area, size));
            if card.place.borrow().shown != position {
                card.show_at(position);
            }
        }
        for card in self.cards.iter_mut().filter(|card| !card.hidden) {
            card.limit_pointer();
        }
        if let Some((directory, last)) = &mut self.snapshots
            && last.elapsed() >= Duration::from_millis(500)
        {
            *last = Instant::now();
            for card in self.cards.iter().filter(|card| !card.hidden) {
                let path = directory.join(format!("{}.{}.png", self.namespace, card.id));
                if let Err(error) = snapshot(&card.window, &card.frame, &path) {
                    eprintln!("{}: snapshot: {error:#}", self.namespace);
                }
            }
        }
    }
}

/// Dragging a card's header moves its layer with the pointer; dropping it
/// keeps the place. The minimize button stays a button.
fn drag(window: &gtk::Window, header: &Header, key: &str, place: &Rc<RefCell<Place>>) {
    let gesture = gtk::GestureDrag::new();
    gesture.set_button(gdk::BUTTON_PRIMARY);
    let row = header.row.clone();
    row.set_cursor_from_name(Some("grab"));
    header.toggle.set_cursor_from_name(Some("default"));
    {
        let (place, row, toggle) = (place.clone(), row.clone(), header.toggle.clone());
        gesture.connect_drag_begin(move |gesture, x, y| {
            let on_button = toggle.compute_bounds(&row).is_some_and(|bounds| {
                bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
            });
            match cursor() {
                Ok(at) if !on_button => {
                    let mut place = place.borrow_mut();
                    place.drag = Some((at, place.shown));
                }
                _ => {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
    }
    {
        let (place, window, row) = (place.clone(), window.clone(), row.clone());
        gesture.connect_drag_update(move |_, x, y| {
            if x.hypot(y) < THRESHOLD && place.borrow().shown == start(&place) {
                return;
            }
            let Ok(to) = cursor() else {
                return;
            };
            let mut place = place.borrow_mut();
            let Some((from, start)) = place.drag else {
                return;
            };
            let size = (window.width(), window.height());
            let moved = start.dragged(from, to);
            let moved = place.area.map_or(moved, |area| moved.within(area, size));
            window.set_margin(Edge::Right, moved.right);
            window.set_margin(Edge::Top, moved.top);
            place.shown = moved;
            row.set_cursor_from_name(Some("grabbing"));
        });
    }
    {
        let (place, key) = (place.clone(), key.to_owned());
        gesture.connect_drag_end(move |_, _, _| {
            row.set_cursor_from_name(Some("grab"));
            let mut place = place.borrow_mut();
            if let Some((_, start)) = place.drag
                && place.shown != start
                && let Err(error) = set_position(&key, Some(place.shown))
            {
                eprintln!("{key}: {error:#}");
            }
            place.drag = None;
        });
    }
    header.row.add_controller(gesture);
    // A double click puts the card back in the stack.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    {
        let key = key.to_owned();
        click.connect_pressed(move |_, presses, _, _| {
            if presses == 2
                && let Err(error) = set_position(&key, None)
            {
                eprintln!("{key}: {error:#}");
            }
        });
    }
    header.row.add_controller(click);
}

/// Where a drag started from, or where the card is when none is under way.
fn start(place: &Rc<RefCell<Place>>) -> Position {
    let place = place.borrow();
    place.drag.map_or(place.shown, |(_, start)| start)
}

/// The pointer, in the desktop's logical pixels.
fn cursor() -> Result<(f64, f64)> {
    #[derive(Deserialize)]
    struct Cursor {
        x: f64,
        y: f64,
    }
    let cursor: Cursor = hyprland::query("cursorpos")?;
    Ok((cursor.x, cursor.y))
}

/// A card as the screen would show it, saved as a PNG.
fn snapshot(window: &gtk::Window, frame: &gtk::Box, path: &Path) -> Result<()> {
    let (width, height) = (frame.width(), frame.height());
    if width <= 0 || height <= 0 {
        return Ok(());
    }
    let paintable = gtk::WidgetPaintable::new(Some(frame));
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
/// rules and then `css`, and places the cards; `tick` updates their content.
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
    let (font_size, opacity) = (panel.font_size, panel.opacity);
    let mut current = Theme::default();
    provider.load_from_string(&(self::css(&current, font_size, opacity) + css));
    let main_loop = glib::MainLoop::new(None, false);
    let failure = Rc::new(RefCell::new(None));
    let windows: Vec<gtk::Window> = panel
        .cards
        .iter()
        .filter(|card| !card.hidden)
        .map(|card| card.window.clone())
        .collect();
    {
        let (main_loop, failure) = (main_loop.clone(), failure.clone());
        glib::timeout_add_local(TICK, move || {
            while let Ok(theme) = themes.try_recv() {
                provider.load_from_string(&(self::css(&theme, font_size, opacity) + css));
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
    for window in &windows {
        window.present();
    }
    main_loop.run();
    match failure.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Whether `WAYLAND_DISPLAY` names a socket a compositor answers on.
fn display_live() -> bool {
    let Some(display) = std::env::var_os("WAYLAND_DISPLAY").map(PathBuf::from) else {
        return false;
    };
    let path = if display.is_absolute() {
        display
    } else {
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
            return false;
        };
        PathBuf::from(runtime).join(display)
    };
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

fn monitor(name: &str) -> Option<gdk::Monitor> {
    let monitors = gdk::Display::default()?.monitors();
    (0..monitors.n_items())
        .filter_map(|index| monitors.item(index)?.downcast::<gdk::Monitor>().ok())
        .find(|monitor| monitor.connector().as_deref() == Some(name))
}

fn follow(configured: Option<String>, mut last: Option<Screen>, screens: Sender<Screen>) {
    loop {
        if let Ok(screen) = locate(configured.as_deref())
            && last.as_ref() != Some(&screen)
        {
            if screens.send(screen.clone()).is_err() {
                return;
            }
            last = Some(screen);
        }
        thread::sleep(POLL);
    }
}

/// The configured monitor while it is connected, else the focused one.
fn locate(configured: Option<&str>) -> Result<Screen> {
    let monitors: Vec<hyprland::Monitor> = hyprland::query("monitors")?;
    configured
        .and_then(|name| monitors.iter().find(|monitor| monitor.name == name))
        .or_else(|| monitors.iter().find(|monitor| monitor.focused))
        .map(|monitor| Screen {
            name: monitor.name.clone(),
            reserved: monitor.reserved,
        })
        .context("No monitor has focus")
}

/// A card is minimized while this file's key exists, so a keybinding's
/// command can flip it as well as the card's own button. The same key names
/// the place a card was dragged to.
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
        private_directory(&file)?;
        fs::write(&file, "")?;
    } else {
        remove(&file)?;
    }
    Ok(())
}

/// Places last across restarts, so they live with Muxscope's state.
fn position_file(key: &str) -> PathBuf {
    muxscope_protocol::state_directory()
        .join("panels")
        .join(format!("{key}.position.json"))
}

/// Where a card was dragged to; `None` while it stacks in the corner.
pub fn position(key: &str) -> Option<Position> {
    let text = crate::safe_file::read_regular_text(&position_file(key), 1024).ok()?;
    serde_json::from_str(&text).ok()
}

/// Keep a card at `position`, or with `None` return it to the stack.
pub fn set_position(key: &str, position: Option<Position>) -> Result<()> {
    let file = position_file(key);
    match position {
        Some(position) => {
            private_directory(&file)?;
            let partial = file.with_extension("json.partial");
            fs::write(&partial, serde_json::to_vec(&position)?)?;
            fs::rename(partial, &file)?;
        }
        None => remove(&file)?,
    }
    Ok(())
}

fn private_directory(file: &Path) -> Result<()> {
    if let Some(directory) = file.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    Ok(())
}

fn remove(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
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

/// The look every panel shares, with rows' text `font_size` pixels before
/// Noctalia's scale over a background `opacity` opaque; each panel adds its
/// own rules after it.
pub fn css(theme: &Theme, font_size: f64, opacity: f64) -> String {
    let font = |offset: f64| theme.px(font_size + offset);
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
        surface = theme.surface.css_alpha(opacity),
        surface_variant = theme.surface_variant.css(),
        outline = theme.outline.css(),
        primary = theme.primary.css(),
        error = theme.error.css(),
        shadow = theme.shadow_css(opacity),
        border = theme.px(1.5),
        radius = theme.radius * 0.7,
        padding_vertical = theme.px(10.0),
        padding_horizontal = theme.px(12.0),
        button = theme.px(6.0),
        body = theme.px(8.0),
        row_vertical = theme.px(4.0),
        row_horizontal = theme.px(6.0),
        title = font(0.5),
        text = font(0.0),
        small = font(-1.0),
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
    fn a_dragged_card_follows_the_pointer_and_stays_on_screen() {
        let start = Position { right: 2, top: 2 };
        // Left and down: farther from the right edge, lower from the top.
        let moved = start.dragged((1000.0, 100.0), (700.0, 350.0));
        assert_eq!(
            moved,
            Position {
                right: 302,
                top: 252
            }
        );
        let area = (1920, 1044);
        let size = (408, 300);
        assert_eq!(moved.within(area, size), moved);
        // Past the right edge, or below the free area, it stops at the edge.
        let far = start.dragged((1000.0, 100.0), (1200.0, 2000.0));
        assert_eq!(far.within(area, size), Position { right: 0, top: 744 });
        // Past the left edge.
        let left = start.dragged((1000.0, 100.0), (-2000.0, 100.0));
        assert_eq!(left.within(area, size).right, 1512);
        // A card larger than the area sits at the corner.
        assert_eq!(
            moved.within((100, 100), size),
            Position { right: 0, top: 0 }
        );
    }

    #[test]
    fn the_css_follows_the_theme() {
        let theme = Theme {
            scale: 2.0,
            shadows: false,
            ..Theme::default()
        };
        let css = css(&theme, 13.0, 1.0);
        assert!(css.contains("font-size: 27px"));
        assert!(!css.contains(&theme.shadow.css_alpha(0.85)));
        // Only the background lets what is beneath show.
        let surface = theme.surface.rgb();
        let see_through = format!("rgba({}, {}, {}, 0.5)", surface.0, surface.1, surface.2);
        assert!(super::css(&theme, 13.0, 0.5).contains(&see_through));
        // Every size follows the rows' text.
        let larger = super::css(&theme, 26.0, 1.0);
        assert!(larger.contains("font-size: 53px") && larger.contains("font-size: 50px"));
    }
}
