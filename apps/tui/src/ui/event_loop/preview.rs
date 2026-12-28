//! Preview capture, terminal fitting, icon setup, and remembered chooser preferences.

use super::super::*;

/// How often the preview reads a screen through the worker.
const WORKER_SCREEN_INTERVAL: Duration = Duration::from_secs(1);

/// The preview's server key for a sandbox agent's screen, which the worker
/// serves: never a tmux server's.
const SANDBOX_PREVIEW: &str = "\x1fsandbox";

/// Where the chooser remembers the Nerd Font code points it last found.
const FONT_RANGES: &str = "nerd_font_ranges";

/// The longest the loop sleeps between frames. Keys and what its threads read
/// wake it sooner.
const IDLE: Duration = Duration::from_millis(100);

/// How long after a key each pass draws: what a key set off, a dialog's answer
/// or a message that goes again, may come without waking the loop.
const IN_USE: Duration = Duration::from_secs(10);

/// How often a chooser with nothing new draws: ages and times pass.
const STILL: Duration = Duration::from_secs(1);

/// Which passes of the loop draw: none that would draw what is on the screen.
pub(super) struct Frames {
    used: Instant,
    drawn: Option<Instant>,
    new: bool,
}

impl Frames {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            used: now,
            drawn: None,
            new: true,
        }
    }

    /// The owner did something.
    pub(super) fn used(&mut self, now: Instant) {
        self.used = now;
    }

    /// Something came that the next frame shows.
    pub(super) fn new_to_show(&mut self) {
        self.new = true;
    }

    /// Whether this pass draws.
    pub(super) fn due(&mut self, now: Instant) -> bool {
        let due = std::mem::take(&mut self.new)
            || now.saturating_duration_since(self.used) < IN_USE
            || (self.drawn).is_none_or(|at| now.saturating_duration_since(at) >= STILL);
        if due {
            self.drawn = Some(now);
        }
        due
    }
}

/// What [`update_preview`] did.
#[derive(Clone, Copy)]
pub(super) struct Captured {
    /// The preview captures a pane here, by `preview_interval`.
    pub here: bool,
    /// The capture differs from what the preview showed.
    pub new: bool,
}

/// How long the loop may sleep after a frame: with a pane `captured` here,
/// until its next capture is due. A screen the worker reads wakes the loop as
/// it comes.
pub(super) fn frame_wait(app: &App, captured: Captured, preview_interval: Duration) -> Duration {
    if captured.here {
        preview_interval
            .saturating_sub(app.preview_time.elapsed())
            .min(IDLE)
    } else {
        IDLE
    }
}

/// Updates the preview capture or sandbox screen for the current frame.
pub(super) fn update_preview(
    app: &mut App,
    terminals: &Terminals,
    size: Size,
    preview_interval: Duration,
    screens_wake: &mpsc::SyncSender<()>,
) -> Captured {
    let preview_shown = app.schedule_manager.is_none()
        && app.tasks_screen.is_none()
        && app.overview.is_none()
        && app.by_state.is_none()
        && !app.chats_shown
        && app.preview_visible(size.width, size.height)
        && !matches!(app.mode, Mode::Help);
    // The selected agent's chat in the preview takes no capture.
    let chat_panel = preview_shown && app.chat_panel_shown();
    if chat_panel {
        app.follow_chat_panel();
    }
    // An agent in no pane here (a sandbox's, another worker's) shows
    // the screen its worker reads, by its process key.
    let target = (preview_shown && !chat_panel)
        .then(|| {
            app.selected_pane().map(Pane::location).or_else(|| {
                app.worker_screen()
                    .map(|key| TerminalRef::new(SANDBOX_PREVIEW.into(), key))
            })
        })
        .flatten();
    // A sandbox's screen is the worker's to give, on its own thread: a
    // sandbox slow to answer never holds the keys up.
    let sandbox_key = target
        .as_ref()
        .filter(|pane| pane.server == SANDBOX_PREVIEW)
        .map(|pane| pane.target.clone());
    if let Some(key) = &sandbox_key {
        let screens = app.sandbox_screens.get_or_insert_with(|| {
            crate::sandboxes_ui::Screens::new(terminals.socket(), screens_wake.clone())
        });
        screens.want(Some((key, WORKER_SCREEN_INTERVAL)));
        let pane = target
            .clone()
            .unwrap_or_else(|| TerminalRef::new(String::new(), String::new()));
        if Some(&pane) != app.preview_pane.as_ref() {
            app.preview_scroll = Scroll::default();
            app.preview = None;
            app.preview_error.clear();
            app.preview_pane = Some(pane);
        }
        match screens.take(key) {
            Some(Ok(preview)) => {
                app.preview = Some(preview);
                app.preview_error.clear();
            }
            Some(Err(error)) => {
                app.preview = None;
                app.preview_error = error;
            }
            None => {}
        }
    } else if let Some(screens) = &app.sandbox_screens {
        screens.want(None);
    }
    let target = target.filter(|_| sandbox_key.is_none());
    let mut captured = Captured {
        here: target.is_some(),
        new: false,
    };
    if let Some(pane) = target
        && (Some(&pane) != app.preview_pane.as_ref()
            || app.preview_time.elapsed() >= preview_interval)
    {
        // Schedule from capture start so capture/render time doesn't
        // accumulate on top of the frame interval.
        app.preview_time = Instant::now();
        if Some(&pane) != app.preview_pane.as_ref() {
            app.preview_scroll = Scroll::default();
        }
        captured.new = Some(&pane) != app.preview_pane.as_ref();
        match terminals.screen_at(&pane) {
            Ok(screen) => {
                fit_preview(app, terminals, &pane, (screen.height, screen.width));
                if !(app.preview.as_ref()).is_some_and(|preview| preview.shows(&screen)) {
                    app.preview = Some(crate::preview::shown(screen));
                    captured.new = true;
                }
                app.preview_error.clear();
            }
            Err(error) => {
                app.preview = None;
                let error = error.to_string();
                captured.new |= app.preview_error != error;
                app.preview_error = error;
            }
        }
        app.preview_pane = Some(pane);
    }
    captured
}

/// Whether exited conversations were hidden when the chooser last changed it.
pub(super) fn load_hide_exited() -> bool {
    remembered("hide_exited").unwrap_or(false)
}

/// The project file rows the owner opened or folded, by the file's place.
pub(super) fn load_file_open() -> HashMap<String, bool> {
    chooser_choices()["project_file_open"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(place, open)| Some((place.clone(), open.as_bool()?)))
        .collect()
}

pub(super) fn save_file_open(open: &HashMap<String, bool>) {
    remember_value("project_file_open", serde_json::json!(open));
}

/// Ask the host to size a previewed pane that is not the preview's size, once
/// per pane and size, again after a while if it still is not: a client that
/// showed its window meanwhile sized it back. Terminals leave panes they may not
/// size as they are, and a failure leaves the preview showing the pane as is.
fn fit_preview(
    app: &mut App,
    terminals: &crate::terminal::Terminals,
    pane: &TerminalRef,
    size: (u16, u16),
) {
    let area = app.preview_area;
    // The screen's size is rows by columns.
    if area.is_empty() || size == (area.height, area.width) {
        return;
    }
    if app
        .preview_fit
        .as_ref()
        .is_some_and(|(fitted, width, height, at)| {
            fitted == pane
                && (*width, *height) == (area.width, area.height)
                && at.elapsed() < PREVIEW_REFIT
        })
    {
        return;
    }
    // Another window: the one held for the last is put back first.
    let held = app.held_fit.borrow_mut().replace(pane.clone());
    if let Some(held) = held.filter(|held| window_of(held) != window_of(pane)) {
        let _ = terminals.unfit(&held, true);
    }
    app.preview_fit = Some((pane.clone(), area.width, area.height, Instant::now()));
    let _ = terminals.fit(app.viewport.as_deref(), pane, area.width, area.height);
}

/// The window a pane's location names.
fn window_of(location: &TerminalRef) -> Option<&str> {
    vendetta_terminal::split_target(&location.target)
        .ok()
        .and_then(|(_, window, _)| window)
}

/// Puts back the window the preview held sized for the chooser's own viewport,
/// as it was, before the chooser shows a pane: the open then decides what that
/// window shows. The preview fits it again if it still shows one there.
pub(super) fn put_back_fit(app: &mut App, terminals: &crate::terminal::Terminals) {
    let held = app.held_fit.borrow_mut().take();
    if let Some(held) = held {
        let _ = terminals.unfit(&held, true);
    }
    app.preview_fit = None;
}

/// Puts back the window the preview held as the chooser closes on an error
/// or a panic; a chooser that opens something puts it back first.
pub(in crate::ui) struct Unfit(
    pub(super) Terminals,
    pub(super) std::rc::Rc<std::cell::RefCell<Option<TerminalRef>>>,
);

impl Drop for Unfit {
    fn drop(&mut self) {
        if let Some(held) = self.1.borrow_mut().take() {
            let _ = self.0.unfit(&held, true);
        }
    }
}

/// Sets the chooser's icons: in `auto`, from the fonts it remembers, with a
/// receiver of the fonts as fontconfig lists them now, or, remembering none,
/// from fontconfig at once.
pub(super) fn start_icons(
    app: &mut App,
    wake: mpsc::SyncSender<()>,
) -> Option<mpsc::Receiver<Vec<(u32, u32)>>> {
    let mode = app.config.icons;
    if mode != vendetta_ui_common::icons::Icons::Auto {
        app.icons = IconSet::detect(mode);
        return None;
    }
    let remembered: Option<Vec<(u32, u32)>> =
        serde_json::from_value(remembered_value(FONT_RANGES)).ok();
    let Some(ranges) = remembered else {
        let ranges = vendetta_ui_common::icons::nerd_fonts();
        remember_value(FONT_RANGES, serde_json::json!(ranges));
        app.icons = IconSet::with_ranges(mode, ranges);
        return None;
    };
    app.icons = IconSet::with_ranges(mode, ranges);
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = sender.send(vendetta_ui_common::icons::nerd_fonts());
        let _ = wake.try_send(());
    });
    Some(receiver)
}

/// Each listed harness that declares its glyph large and whose glyph is one
/// character, with its colour.
pub(super) fn large_icon_requests(icons: &IconSet) -> Vec<(String, char, [u8; 3])> {
    crate::harnesses::ids()
        .into_iter()
        .filter(|provider| crate::harnesses::get(provider).is_some_and(|h| h.icon.large_glyph))
        .filter_map(|provider| {
            let (glyph, color) = icons.badge(&provider);
            let mut chars = glyph.chars();
            let (Some(glyph), None, Color::Rgb(red, green, blue)) =
                (chars.next(), chars.next(), color)
            else {
                return None;
            };
            Some((provider, glyph, [red, green, blue]))
        })
        .collect()
}

pub(super) fn remember_font_ranges(ranges: &[(u32, u32)]) {
    remember_value(FONT_RANGES, serde_json::json!(ranges));
}

#[cfg(test)]
mod tests {
    use super::super::super::{flow_tests::Flow, tests::*};
    use super::*;
    use serde_json::{Value, json};

    const INTERVAL: Duration = Duration::from_millis(33);
    const WIDE: Size = Size::new(200, 50);

    /// A chooser on a sandbox's agent, and what its worker answers for its screen.
    fn sandbox_app(
        flow: &Flow,
        screen: impl FnMut(&Value) -> Result<Value, String> + Send + 'static,
    ) -> App {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        let handle = crate::sandboxes_ui::handle("sandbox:one");
        app.unplaced = vec![vendetta_protocol::agent::Agent {
            pid: handle,
            ..app.panes[0].agents[0].clone()
        }];
        app.teams.sandboxes.insert(
            handle,
            crate::sandboxes_ui::SandboxAgent {
                process_key: "sandbox:one".into(),
                ..Default::default()
            },
        );
        app.rebuild();
        app.selected = app
            .rows
            .iter()
            .position(|row| row.hostless() == Some(0))
            .unwrap();
        flow.worker.reply(
            "list_agents",
            json!({"agents": [{"id": "s1", "process_key": "sandbox:one"}]}),
        );
        flow.worker.answer("screen", screen);
        app
    }

    /// The loop sleeps while an agent's screen is the worker's to read, before
    /// one comes and after, read or refused; one that came wakes it.
    #[test]
    fn the_loop_sleeps_until_the_worker_brings_a_screen() {
        for refused in [false, true] {
            let flow = Flow::new();
            let (answer, answers) = mpsc::channel::<()>();
            let mut app = sandbox_app(&flow, move |_| {
                let _ = answers.recv();
                match refused {
                    true => Err("sandbox_stopped: The sandbox is stopped.".into()),
                    false => Ok(json!({"cols": 40, "rows": 3, "lines": [[{"t": "IN THE BOX"}]]})),
                }
            });
            let (wake, woken) = mpsc::sync_channel(1);
            let wait = |app: &mut App| {
                let captured = update_preview(app, &flow.terminals, WIDE, INTERVAL, &wake);
                frame_wait(app, captured, INTERVAL)
            };
            assert_eq!(wait(&mut app), IDLE);
            assert!(app.preview.is_none() && app.preview_error.is_empty());
            answer.send(()).unwrap();
            woken.recv_timeout(Duration::from_secs(20)).unwrap();
            assert_eq!(wait(&mut app), IDLE);
            assert_eq!(app.preview.is_some(), !refused);
            assert_eq!(app.preview_error.contains("is stopped"), refused);
            assert_eq!(wait(&mut app), IDLE);
        }
    }

    /// A chooser nobody touches draws what is new and once a second, not every
    /// pass; for a while after a key, every pass.
    #[test]
    fn a_still_chooser_draws_only_what_is_new_and_once_a_second() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        let drawn = |frames: &mut Frames, from: Duration| {
            (0..100)
                .filter(|pass| frames.due(start + from + *pass * IDLE))
                .count()
        };
        assert_eq!(drawn(&mut frames, Duration::ZERO), 100);
        assert_eq!(drawn(&mut frames, IN_USE), 10);
        frames.new_to_show();
        assert!(frames.due(start + IN_USE * 2));
        assert!(!frames.due(start + IN_USE * 2 + IDLE));
        frames.used(start + IN_USE * 3);
        assert_eq!(drawn(&mut frames, IN_USE * 3), 100);
    }

    /// A pane captured as it was, or refused for the same reason, is nothing new.
    #[test]
    fn a_capture_like_the_last_is_nothing_new() {
        let flow = Flow::new();
        let mut app = sandbox_app(&flow, |_| Ok(json!({})));
        app.selected = app.rows.iter().position(|row| row.pane.is_some()).unwrap();
        let (wake, _woken) = mpsc::sync_channel(1);
        let mut capture = || update_preview(&mut app, &flow.terminals, WIDE, Duration::ZERO, &wake);
        let first = capture();
        assert!(first.here && first.new);
        let again = capture();
        assert!(again.here && !again.new);
        let screen = |text: &str| vendetta_terminal::Screen {
            text: text.into(),
            width: 6,
            height: 1,
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
            title: None,
        };
        let shown = crate::preview::shown(screen("one"));
        let titled = vendetta_terminal::Screen {
            title: Some("busy".into()),
            ..screen("one")
        };
        assert!(shown.shows(&titled) && !shown.shows(&screen("two")));
    }

    #[test]
    fn the_loop_sleeps_with_no_terminal_previewed_and_paces_a_pane_here() {
        let flow = Flow::new();
        let mut app = sandbox_app(&flow, |_| Ok(json!({})));
        let (wake, _woken) = mpsc::sync_channel(1);
        let wait = |app: &mut App, size| {
            let captured = update_preview(app, &flow.terminals, size, INTERVAL, &wake);
            frame_wait(app, captured, INTERVAL)
        };
        // Too narrow for a preview.
        assert_eq!(wait(&mut app, Size::new(60, 20)), IDLE);
        // Its chat in the preview.
        app.chat_panel = true;
        assert_eq!(wait(&mut app, WIDE), IDLE);
        app.chat_panel = false;
        // A pane here is due again within the frame interval.
        app.selected = app.rows.iter().position(|row| row.pane.is_some()).unwrap();
        assert!(wait(&mut app, WIDE) <= INTERVAL);
        assert!(app.preview_time.elapsed() < Duration::from_secs(10));
        // Nothing selected.
        app.query = "no such agent".into();
        app.rebuild();
        assert!(app.selected_pane().is_none());
        assert_eq!(wait(&mut app, WIDE), IDLE);
    }
}
