//! A panel of cards in one column, in the top-right corner of a monitor.
//! Each card is its own layer that never takes the keyboard and takes the
//! pointer only over the card; together they act as one window. The shown
//! cards stack in order, so one appearing pushes those below it down.
//! Dragged by any header, the column moves as one and stays where it is
//! dropped, across restarts. It stays on a configured monitor or follows the
//! focused one. Each card minimizes to its header.
use crate::theme::{self, Theme};
use anyhow::{Context, Result};
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::Deserialize;
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use vendetta_ui_common::cards::{self, Position};
use vendetta_ui_common::hyprland;

/// How often the focused monitor is checked.
const POLL: Duration = Duration::from_millis(250);
/// How often a panel's loop runs.
const TICK: Duration = Duration::from_millis(100);
/// A directory where panels save a picture of each card, for tests and for
/// checking a panel's look when no screen shows it.
const SNAPSHOTS: &str = "VENDETTA_PANEL_SNAPSHOTS";
/// From the screen's edges and any bar to the cards.
const EDGE: f64 = 16.0;
/// Between stacked cards.
const GAP: f64 = 10.0;
/// Transparent room around a card for its shadow.
const ROOM: f64 = 14.0;
/// How far the pointer moves before a press on a header becomes a drag.
const THRESHOLD: f64 = 4.0;
/// The card's padding and border on each side, before Noctalia's scale.
const INSET: f64 = 13.5;
/// How long a card that opens on hover stays open after the pointer leaves.
const GRACE: Duration = Duration::from_millis(400);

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

/// The monitor the cards are on, and its area free of bars.
#[derive(Clone, Debug, PartialEq)]
struct Screen {
    name: String,
    reserved: [i32; 4],
    /// Its top-left corner and size in the layout's pixels, the pointer's.
    origin: (f64, f64),
    size: (f64, f64),
}

/// Whether the pointer is over a card, or when it left.
type Pointer = (bool, Option<Instant>);

/// The column: what its layout and a drag by any header share.
#[derive(Default)]
struct Stack {
    /// Where the column's top-right corner is now.
    shown: Position,
    /// The free area of the monitor, once known.
    area: Option<(i32, i32)>,
    /// The column's width and its top card's height, kept on screen.
    size: (i32, i32),
    /// From where the pointer and the column started, while dragging.
    drag: Option<((f64, f64), Position)>,
    /// Each shown card's layer, and how far below the column's top it is.
    layers: Vec<(gtk::Window, i32)>,
}

/// One card, on its own layer: a header that stays, a body that minimizing
/// hides, and what shows instead while minimized, such as fresh notifications.
pub struct Card {
    pub header: Header,
    pub body: gtk::Box,
    pub peek: gtk::Box,
    window: gtk::Window,
    frame: gtk::Box,
    id: String,
    key: String,
    /// While it opens on hover: where the pointer is.
    hover: Option<Rc<std::cell::Cell<Pointer>>>,
    /// Where the layer is now.
    shown: Position,
    /// The width the body's content gets while shown.
    content: i32,
    /// The monitor the layer was put on. Moving remaps the surface.
    placed: Option<String>,
    applied: Option<(u64, bool, bool, bool)>,
    input: Option<[i32; 4]>,
    hidden: bool,
    /// Its own text size instead of the panel's.
    font_size: Option<f64>,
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
        cards::minimized(&self.key, self.hover.is_some())
    }

    /// The width the body's rows get, for laying out wrapped text.
    pub fn width(&self) -> i32 {
        self.content
    }

    /// Whether the pointer is over it, or left only a moment ago.
    fn hovered(&self) -> bool {
        self.hover.as_ref().is_some_and(|hover| {
            let (inside, left) = hover.get();
            inside || left.is_some_and(|left| left.elapsed() < GRACE)
        })
    }

    /// Empty the body, and what shows while minimized, for new content.
    pub fn clear(&self) {
        for part in [&self.body, &self.peek] {
            while let Some(child) = part.first_child() {
                part.remove(&child);
            }
        }
    }

    /// The layer's natural size, the card with the room around it, in
    /// logical pixels.
    fn size(&self) -> (i32, i32) {
        let (_, width, _, _) = self.frame.measure(gtk::Orientation::Horizontal, -1);
        let (_, height, _, _) = self.frame.measure(gtk::Orientation::Vertical, width);
        (width, height)
    }

    fn show_at(&mut self, position: Position) {
        self.window.set_margin(Edge::Right, position.right);
        self.window.set_margin(Edge::Top, position.top);
        self.shown = position;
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
    /// Names the place the column was dragged to.
    stack_key: String,
    stack: Rc<RefCell<Stack>>,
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
            vendetta_instance::Builder::new()
                .name("panel-placement".into())
                .spawn(move || follow(monitor, screen, sender))
                .context("could not start following the monitors")?;
        }
        Ok(Self {
            cards: Vec::new(),
            namespace,
            stack_key: cards::key(namespace, "stack"),
            stack: Rc::default(),
            level,
            width,
            opacity,
            font_size,
            screens,
            screen,
            snapshots: vendetta_instance::var_os(SNAPSHOTS)
                .map(|directory| (PathBuf::from(directory), Instant::now())),
        })
    }

    /// Add a card below the others; `id` keeps its minimized state. With
    /// `hover`, it shows only its header until the pointer is over it or its
    /// button keeps it open. `font_size` replaces the panel's for its text.
    pub fn add(
        &mut self,
        id: &str,
        icon: &str,
        title: &str,
        hover: bool,
        font_size: Option<f64>,
    ) -> &Card {
        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .build();
        window.add_css_class("vendetta-panel");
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
        if font_size.is_some() {
            frame.add_css_class(&sized(self.cards.len()));
        }
        // A minimized card shrinks toward the right edge.
        frame.set_halign(gtk::Align::End);
        let header = Header::new(icon, title);
        let key = cards::key(self.namespace, id);
        {
            let key = key.clone();
            header.toggle.connect_clicked(move |_| {
                let minimized = !cards::minimized(&key, hover);
                if let Err(error) = cards::set_minimized(&key, hover, minimized) {
                    eprintln!("{key}: {error:#}");
                }
            });
        }
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.add_css_class("panel-body");
        let peek = gtk::Box::new(gtk::Orientation::Vertical, 2);
        peek.add_css_class("panel-body");
        frame.append(&header.row);
        frame.append(&peek);
        frame.append(&body);
        window.set_child(Some(&frame));
        drag(&header, &self.stack_key, &self.stack);
        // Where the pointer is comes from Hyprland each tick: a card that
        // grows or moves under it gets no enter or leave of its own.
        let hover = hover.then(|| Rc::new(std::cell::Cell::new((false, None))));
        self.cards.push(Card {
            header,
            body,
            peek,
            window,
            frame,
            id: id.to_owned(),
            key,
            hover,
            shown: Position::default(),
            content: self.width as i32 - 2 * INSET.round() as i32,
            placed,
            applied: None,
            input: None,
            hidden: false,
            font_size,
        });
        self.cards.last().expect("a card was just added")
    }

    /// Note which cards that open on hover the pointer is over: the card
    /// itself, not the room around it for its shadow.
    fn follow_pointer(&self, room: i32) {
        if self.cards.iter().all(|card| card.hover.is_none()) {
            return;
        }
        let (Some(screen), Ok((x, y))) = (&self.screen, cursor()) else {
            return;
        };
        let [_, reserved_top, reserved_right, _] = screen.reserved.map(f64::from);
        let right = screen.origin.0 + screen.size.0 - reserved_right;
        let top = screen.origin.1 + reserved_top;
        let room = f64::from(room);
        for card in &self.cards {
            let Some(hover) = &card.hover else { continue };
            let size = (
                f64::from(card.window.width()),
                f64::from(card.window.height()),
            );
            let inside = !card.hidden && over((x, y), (right, top), card.shown, size, room);
            let (was, left) = hover.get();
            hover.set(match (inside, was) {
                (true, _) => (true, None),
                (false, true) => (false, Some(Instant::now())),
                (false, false) => (false, left),
            });
        }
    }

    /// Follow the theme's scale, the monitor, each card's minimized state,
    /// and the column's place, and keep the pointer only over the cards.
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
        self.follow_pointer(room);
        let edge = (theme.px(EDGE).round() as i32 - room).max(0);
        let gap = theme.px(GAP).round() as i32;
        let (mut offset, mut layers, mut size) = (0, Vec::new(), (0, 0));
        for card in self.cards.iter_mut().filter(|card| !card.hidden) {
            let minimized = card.minimized();
            // A card that opens on hover shows its rows while hovered.
            let folded = minimized && !card.hovered();
            // Rows that show while folded keep the card's width.
            let peeking = folded && card.peek.first_child().is_some();
            let applied = (theme.scale.to_bits(), folded, minimized, peeking);
            card.content = width - 2 * theme.px(INSET).round() as i32;
            if card.applied != Some(applied) {
                card.body.set_visible(!folded);
                card.peek.set_visible(peeking);
                card.header.show_minimized(minimized, card.hover.is_some());
                card.frame
                    .set_size_request(if folded && !peeking { -1 } else { width }, -1);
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
            let (width, height) = card.size();
            if layers.is_empty() {
                size.1 = height;
            }
            size.0 = size.0.max(width);
            layers.push((card.window.clone(), offset));
            offset += height - 2 * room + gap;
        }
        let anchor = {
            let mut stack = self.stack.borrow_mut();
            stack.area = area;
            stack.size = size;
            stack.layers = layers;
            // A drag moves the layers itself.
            if stack.drag.is_some() {
                None
            } else {
                let saved = cards::position(&self.stack_key).unwrap_or(Position {
                    right: edge,
                    top: edge,
                });
                stack.shown = area.map_or(saved, |area| saved.within(area, size));
                Some((
                    stack.shown,
                    stack
                        .layers
                        .iter()
                        .map(|(_, offset)| *offset)
                        .collect::<Vec<_>>(),
                ))
            }
        };
        if let Some((anchor, offsets)) = anchor {
            for (card, offset) in self
                .cards
                .iter_mut()
                .filter(|card| !card.hidden)
                .zip(offsets)
            {
                let position = Position {
                    right: anchor.right,
                    top: anchor.top + offset,
                };
                if card.shown != position {
                    card.show_at(position);
                }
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

/// Whether `pointer` is over a card whose layer, `size` with `room` for its
/// shadow on every side, sits at `shown` from the free area's top-right
/// `corner`, all in the layout's pixels.
fn over(
    pointer: (f64, f64),
    corner: (f64, f64),
    shown: Position,
    size: (f64, f64),
    room: f64,
) -> bool {
    let right = corner.0 - f64::from(shown.right);
    let top = corner.1 + f64::from(shown.top);
    (right - size.0 + room..=right - room).contains(&pointer.0)
        && (top + room..=top + size.1 - room).contains(&pointer.1)
}

/// Dragging any card's header moves the whole column with the pointer;
/// dropping it keeps the place. The minimize button stays a button.
fn drag(header: &Header, key: &str, stack: &Rc<RefCell<Stack>>) {
    let gesture = gtk::GestureDrag::new();
    gesture.set_button(gdk::BUTTON_PRIMARY);
    let row = header.row.clone();
    row.set_cursor_from_name(Some("grab"));
    header.toggle.set_cursor_from_name(Some("default"));
    {
        let (stack, row, toggle) = (stack.clone(), row.clone(), header.toggle.clone());
        gesture.connect_drag_begin(move |gesture, x, y| {
            let on_button = toggle.compute_bounds(&row).is_some_and(|bounds| {
                bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
            });
            match cursor() {
                Ok(at) if !on_button => {
                    let mut stack = stack.borrow_mut();
                    stack.drag = Some((at, stack.shown));
                }
                _ => {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
    }
    {
        let (stack, row) = (stack.clone(), row.clone());
        gesture.connect_drag_update(move |_, x, y| {
            if x.hypot(y) < THRESHOLD && stack.borrow().shown == start(&stack) {
                return;
            }
            let Ok(to) = cursor() else {
                return;
            };
            let mut stack = stack.borrow_mut();
            let Some((from, start)) = stack.drag else {
                return;
            };
            let moved = start.dragged(from, to);
            let moved = stack
                .area
                .map_or(moved, |area| moved.within(area, stack.size));
            for (window, offset) in &stack.layers {
                window.set_margin(Edge::Right, moved.right);
                window.set_margin(Edge::Top, moved.top + offset);
            }
            stack.shown = moved;
            row.set_cursor_from_name(Some("grabbing"));
        });
    }
    {
        let (stack, key) = (stack.clone(), key.to_owned());
        gesture.connect_drag_end(move |_, _, _| {
            row.set_cursor_from_name(Some("grab"));
            let mut stack = stack.borrow_mut();
            if let Some((_, start)) = stack.drag
                && stack.shown != start
                && let Err(error) = cards::set_position(&key, Some(stack.shown))
            {
                eprintln!("{key}: {error:#}");
            }
            stack.drag = None;
        });
    }
    header.row.add_controller(gesture);
    // A double click puts the column back in the corner.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    {
        let key = key.to_owned();
        click.connect_pressed(move |_, presses, _, _| {
            if presses == 2
                && let Err(error) = cards::set_position(&key, None)
            {
                eprintln!("{key}: {error:#}");
            }
        });
    }
    header.row.add_controller(click);
}

/// Where a drag started from, or where the column is when none is under way.
fn start(stack: &Rc<RefCell<Stack>>) -> Position {
    let stack = stack.borrow();
    stack.drag.map_or(stack.shown, |(_, start)| start)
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
    let sizes: Vec<(usize, f64)> = panel
        .cards
        .iter()
        .enumerate()
        .filter_map(|(index, card)| Some((index, card.font_size?)))
        .collect();
    // The shared rules, each sized card's text, then the panel's own rules.
    let styles = move |theme: &Theme| {
        let mut styles = self::css(theme, font_size, opacity);
        for &(index, size) in &sizes {
            styles += &fonts(theme, size, &format!(".{} ", sized(index)));
        }
        styles + css
    };
    let mut current = Theme::default();
    provider.load_from_string(&styles(&current));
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
                provider.load_from_string(&styles(&theme));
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
    let Some(display) = vendetta_instance::var_os("WAYLAND_DISPLAY").map(PathBuf::from) else {
        return false;
    };
    let path = if display.is_absolute() {
        display
    } else {
        let Some(runtime) = vendetta_instance::var_os("XDG_RUNTIME_DIR") else {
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
            origin: (f64::from(monitor.x), f64::from(monitor.y)),
            size: (
                f64::from(monitor.width) / monitor.scale,
                f64::from(monitor.height) / monitor.scale,
            ),
        })
        .context("No monitor has focus")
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

    /// The button's sign and tooltip; with `hover`, it keeps the rows open.
    pub fn show_minimized(&self, minimized: bool, hover: bool) {
        self.toggle.set_label(if minimized { "+" } else { "−" });
        self.toggle.set_tooltip_text(Some(match (minimized, hover) {
            (true, false) => "Restore",
            (false, false) => "Minimize",
            (true, true) => "Keep open",
            (false, true) => "Close",
        }));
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

/// The class of the card at `index` with a text size of its own.
fn sized(index: usize) -> String {
    format!("panel-card-{index}")
}

/// Text sizes from rows' `font_size` before Noctalia's scale, for what is
/// under `scope`, or everything.
fn fonts(theme: &Theme, font_size: f64, scope: &str) -> String {
    let font = |offset: f64| theme.px(font_size + offset);
    let (title, text, small) = (font(0.5), font(0.0), font(-1.0));
    format!(
        "
        {scope}.panel-icon, {scope}.panel-title, {scope}.panel-button {{ font-size: {title}px; }}
        {scope}.panel-row, {scope}.panel-text {{ font-size: {text}px; }}
        {scope}.panel-summary, {scope}.panel-muted, {scope}.panel-error {{ font-size: {small}px; }}
        "
    )
}

/// The look every panel shares, with rows' text `font_size` pixels before
/// Noctalia's scale over a background `opacity` opaque; each panel adds its
/// own rules after it. `panel-text` is text at the rows' size.
pub fn css(theme: &Theme, font_size: f64, opacity: f64) -> String {
    let rules = format!(
        "
        window.vendetta-panel {{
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
        }}
        .panel-title {{
            color: {on_surface};
            font-weight: 600;
        }}
        .panel-summary {{
            color: {on_surface_variant};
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
        }}
        .panel-link:hover {{
            background-color: {surface_variant};
        }}
        .panel-muted {{
            color: {on_surface_variant};
        }}
        .panel-error {{
            color: {error};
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
    );
    rules + &fonts(theme, font_size, "")
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // A card with a size of its own sizes only what is in it.
        let card = fonts(&theme, 17.0, ".panel-card-2 ");
        assert!(
            card.contains(
                ".panel-card-2 .panel-row, .panel-card-2 .panel-text { font-size: 34px; }"
            )
        );
    }

    #[test]
    fn the_pointer_is_over_a_card_but_not_its_shadows_room() {
        // A monitor at x 2560 of the layout, 5120 wide, with a 37 pixel bar.
        let corner = (2560.0 + 5120.0, 37.0);
        let shown = Position { right: 2, top: 2 };
        let size = (408.0, 120.0);
        let over = |x: f64, y: f64| over((x, y), corner, shown, size, 14.0);
        // The card spans x 7284..=7664 and y 53..=145.
        assert!(over(7300.0, 60.0));
        assert!(over(7664.0, 145.0));
        assert!(!over(7670.0, 60.0), "in the room for its shadow");
        assert!(!over(7300.0, 150.0));
        assert!(!over(7280.0, 60.0));
    }
}
