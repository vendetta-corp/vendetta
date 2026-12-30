//! The chooser's loop: background reads, polling screens, capture, drawing, and events.

mod preview;
mod worker;

pub(in crate::ui) use preview::Unfit;

use super::*;
use preview::{
    Frames, frame_wait, large_icon_requests, load_file_open, load_hide_exited, put_back_fit,
    remember_font_ranges, save_file_open, start_icons, update_preview,
};
use worker::{Background, Origin, origin_project};

pub fn run(
    terminals: Terminals,
    client: Option<String>,
    config: Config,
    overview: bool,
    chats: bool,
) -> Result<()> {
    // Capture the invoking context before asynchronous discovery or navigation.
    // An explicit popup client takes precedence over inherited pane variables.
    // The origin is its session name plus the exact active pane, which selects
    // the current agent when its row is visible.
    // Launches started here follow the terminal the owner is looking through.
    let viewport = terminals.current_viewport(client.as_deref()).ok().flatten();
    let launch_terminal = viewport
        .as_deref()
        .and_then(|viewport| terminals.innermost_kind(viewport));
    let terminals = terminals.preferring(launch_terminal.clone());
    // Taken at the first panes that list it: `Some(None)` once used or not found.
    let mut initial_project: Option<Option<Origin>> = None;
    let mut origin_asked = false;
    let mut origin_pending: Option<(String, Instant)> = None;
    // A key pressed before the origin is placed: the owner has moved, and the
    // late placement keeps their selection.
    let mut keyed_before_origin = false;
    let refresh = Duration::from_millis(config.refresh_ms);
    let preview_interval = Duration::from_secs_f64(1.0 / f64::from(config.preview.fps));
    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let screens_wake = wake_sender.clone();
    let waker = std::task::Waker::from(std::sync::Arc::new(UiWake(wake_sender.clone())));
    let mut bg = Background::start(
        &terminals,
        &client,
        config.history.clone(),
        refresh,
        config.large_icons,
        wake_sender.clone(),
    );
    crate::wake_after_background(wake_sender.clone());
    let mut app = App::new(config);
    app.reread = bg.reread.clone();
    app.viewport = viewport.clone();
    let _unfit = Unfit(terminals.clone(), app.held_fit.clone());
    app.wake = Some(wake_sender.clone());
    // The fonts as last seen draw at once; fontconfig, slow to ask, is asked
    // again beside the first reads, and a change redraws.
    let icons_checked = start_icons(&mut app, wake_sender.clone());
    app.hide_exited = load_hide_exited();
    app.visits = super::switcher::load_visits();
    app.folded_teams = super::rebuild::load_folded_teams();
    app.reading = true;
    app.file_open = load_file_open();
    app.hub_refresh = Some(bg.hub_refresh.clone());
    let mut icons_drawn = None;
    if overview {
        app.overview = Some(crate::pages_ui::Screen::new(
            terminals.clone(),
            true,
            app.wake.clone(),
        ));
    }
    if chats {
        app.show_chats();
    } else if !app.config.exit_on_jump
        || app.config.preview.show == crate::config::PreviewShow::Chat
    {
        // A chooser that stays open, or shows chats in its preview, links at
        // once: its rows show what each agent's chat holds unread.
        app.chats = Some(crate::chat::ChatView::new(&app.config, app.wake.clone()));
    }
    let mut terminal = ratatui::init();
    let mut native = false;
    let result = (|| -> Result<Option<TerminalRef>> {
        execute!(
            std::io::stdout(),
            event::EnableMouseCapture,
            event::EnableBracketedPaste,
            event::EnableFocusChange,
            // Modified keys (Shift+Enter), in either of tmux's formats: the
            // crossterm in vendor/ reads xterm's `CSI 27;…~` too.
            crossterm::style::Print("\x1b[>4;2m")
        )?;
        let mut events = event::EventStream::new();
        // The second Escape of an Alt+Esc split by `escapes`.
        let mut pending: Option<Event> = None;
        let mut frames = Frames::new(Instant::now());
        // Resized since the last frame. A size that changed and changed back is
        // the last frame's again, but the terminal cut what the frame drew.
        let mut resized = false;
        let mut event_context = std::task::Context::from_waker(&waker);
        // Leaves the chooser for `target`; with `exit_on_jump` off, shows it
        // and stays, and only Abort (`abort`) closes the chooser.
        macro_rules! leave {
            ($target:expr, $abort:expr) => {{
                let target: Option<TerminalRef> = $target;
                if app.config.exit_on_jump || $abort {
                    return Ok(target);
                }
                if let Some(target) = target {
                    app.visit_target(&target);
                    put_back_fit(&mut app, &terminals);
                    if let Err(error) = terminals.show(client.as_deref(), &target) {
                        app.error = error.to_string();
                    }
                }
                continue;
            }};
        }
        loop {
            if app.close {
                return Ok(None);
            }
            if app.config.large_icons && icons_drawn != Some(crate::harnesses::generation()) {
                icons_drawn = Some(crate::harnesses::generation());
                let _ = bg.icon_request.send(large_icon_requests(&app.icons));
            }
            if let Ok(icons) = bg.icon_receiver.try_recv() {
                app.large_icons = icons
                    .into_iter()
                    .filter_map(|(provider, icon)| Some((provider, icon.start().ok()?)))
                    .collect();
            }
            if let Some(graphics) = bg.graphics_checked.as_ref().and_then(|g| g.try_recv().ok()) {
                bg.graphics_checked = None;
                app.set_graphics(graphics);
            }
            app.poll_screens();
            let here = app.presence.here(Instant::now());
            if let Some(chats) = app.chats.as_mut() {
                chats.set_here(here);
                chats.set_in_front(app.presence.in_front());
                if chats.poll() {
                    frames.new_to_show();
                }
                // A plugin's chat menu item asked to show its page.
                if let Some((plugin, page)) = chats.take_follow() {
                    app.open_plugin_page(&plugin, &page, &terminals);
                }
            }
            app.forget_deleted_chats();
            if let Some(ranges) = icons_checked.as_ref().and_then(|r| r.try_recv().ok())
                && ranges != app.icons.ranges()
            {
                remember_font_ranges(&ranges);
                app.icons = IconSet::with_ranges(app.config.icons, ranges);
            }
            if bg.masters.try_recv().is_ok() {
                app.focus_master();
            }
            if let Some(outcome) = app
                .overview
                .as_mut()
                .and_then(crate::pages_ui::Screen::poll)
                && let Some(target) =
                    overview_outcome(&mut app, outcome, &terminals, &launch_terminal)?
            {
                leave!(target, false);
            }
            if let Some((clean, message)) = app.stopping.as_ref().and_then(|r| r.try_recv().ok()) {
                if clean {
                    app.notice = message;
                } else {
                    app.error = message;
                }
                app.stopping = None;
            }
            if let Some(outcome) = app.restarting.as_ref().and_then(|r| r.try_recv().ok()) {
                app.restarting = None;
                app.notice.clear();
                match outcome {
                    Restarted::Done(message) => app.notice = message,
                    // Busy: ask again, to force it, unless another dialog is open.
                    Restarted::Busy(target, headless) if matches!(app.mode, Mode::Normal) => {
                        app.mode = Mode::Restart {
                            target,
                            force: true,
                            headless,
                        };
                    }
                    Restarted::Busy(target, _) => {
                        app.error = format!(
                            "{} is working or waiting on a question; it was not restarted.",
                            target_name(&target)
                        );
                    }
                    Restarted::Failed(message) => app.error = message,
                }
            }
            app.poll_marks();
            app.poll_deletion();
            app.poll_team_change();
            app.poll_file_change();
            app.poll_pin();
            while let Ok(result) = bg.hub.try_recv() {
                app.hub = match result {
                    Ok(None) => crate::tasks_ui::Hub::Off,
                    Ok(Some(list)) => crate::tasks_ui::Hub::Ready(list),
                    Err(error) => crate::tasks_ui::Hub::Failed(error),
                };
            }
            if let Some(dialog) = &mut app.session_dialog
                && let Some(Ok(target)) = dialog.outcome()
            {
                leave!(Some(target), false);
            }
            if let Some(dialog) = &mut app.launch_dialog {
                dialog.adopt_default_provider();
                dialog.settle();
            }
            if let Some(dialog) = &mut app.launch_dialog
                && let Some(Ok(target)) = dialog.outcome()
            {
                app.launched = target.map(|target| AwaitedStart {
                    target,
                    opens_chat: dialog.opens_chat,
                });
                // A manager without its brief keeps the dialog open to say so.
                if dialog.manager() && !dialog.warned() {
                    app.notice = "The new manager has its brief.".into();
                }
                // Nothing here is selected for it.
                if let Some(on) = dialog.started_on() {
                    let started = format!("Started on {on}.");
                    app.notice = match app.notice.is_empty() || !dialog.manager() {
                        true => started,
                        false => format!("{started} {}", app.notice),
                    };
                }
                if dialog.manager() {
                    app.tags.clear();
                }
                if !dialog.warned() {
                    app.launch_dialog = None;
                }
                app.query.clear();
                app.agent_filter = View::All;
                app.attention_only = false;
                app.focus = Focus::Tree;
                app.changed();
                // Listed before the launch said where it went: selected now,
                // in the frame that says it started.
                app.reveal_launched();
            }
            if let Some(dialog) = &mut app.project_dialog
                && dialog.outcome() == Some(true)
            {
                app.notice = "Project saved.".into();
                app.project_dialog = None;
            }
            if let Some(dialog) = &mut app.team_dialog
                && let Some(notice) = dialog.outcome()
            {
                app.notice = notice;
                app.team_dialog = None;
            }
            app.worker_outdated = bg
                .worker_outdated
                .load(std::sync::atomic::Ordering::Relaxed);
            app.settle_rows();
            if !app.rows_held() {
                while let Ok(schedules) = bg.schedules.try_recv() {
                    match schedules {
                        Ok((observed_at, snapshot)) => {
                            // Read every second, and mostly as it was.
                            let same = app.worker_error.is_none()
                                && app.scheduler_running == snapshot.running
                                && app.schedules == snapshot.records
                                && app.schedule_runs == snapshot.runs;
                            app.schedules = snapshot.records;
                            app.schedule_runs = snapshot.runs;
                            app.scheduler_running = snapshot.running;
                            if let Some(manager) = &mut app.schedule_manager {
                                manager.refresh(&app.schedules, observed_at);
                            }
                            app.worker_error = None;
                            // Not before the panes, read well or not: the tree shows whole.
                            if !same {
                                frames.new_to_show();
                            }
                            if !same && !app.reading {
                                app.rebuild();
                            }
                        }
                        Err(error) => {
                            if app.worker_error.as_ref() != Some(&error) {
                                frames.new_to_show();
                            }
                            app.worker_error = Some(error);
                        }
                    }
                }
                while let Ok(result) = bg.panes.try_recv() {
                    let first = std::mem::take(&mut app.reading);
                    match result {
                        // Asked before a change this chooser made: the next is newer.
                        Ok((.., asked)) if app.stale_read(asked) => {}
                        Ok((panes, unplaced, history, listed, teams, server, _)) => {
                            app.server = server;
                            app.panes = panes;
                            app.unplaced = unplaced;
                            app.teams = teams;
                            app.name_chats_worker();
                            app.relist_launch();
                            // The worker's first listing takes its own order: the
                            // snapshot's was the last chooser's, not this one's.
                            let first = listed && !app.history_listed;
                            app.history_listed |= listed;
                            app.refresh_history(history, !first);
                            if !origin_asked {
                                origin_asked = true;
                                // Found by now, or not worth waiting for.
                                match bg.origin.recv_timeout(Duration::from_millis(500)) {
                                    Ok(Some(pane)) => origin_pending = Some((pane, Instant::now())),
                                    _ => initial_project = Some(None),
                                }
                            }
                            // A pane just made, as the chooser's own, may be
                            // listed only a moment later.
                            if let Some((pane, since)) = origin_pending.clone() {
                                if let Some(found) = origin_project(&app.panes, &pane) {
                                    initial_project = Some(Some(found));
                                    origin_pending = None;
                                } else if since.elapsed() >= Duration::from_secs(2) {
                                    initial_project = Some(None);
                                    origin_pending = None;
                                }
                            }
                            if let Some((origin, pane)) =
                                initial_project.as_mut().and_then(Option::take)
                            {
                                // Its record's, by the pane opened from, else its session's first.
                                let project = pane
                                    .as_ref()
                                    .and_then(|(session, id)| {
                                        app.panes
                                            .iter()
                                            .find(|p| p.session == *session && p.id == *id)
                                    })
                                    .or_else(|| {
                                        app.panes.iter().find(|pane| pane.session_name == origin)
                                    })
                                    .map_or(origin.as_str(), |pane| app.pane_project(pane))
                                    .to_owned();
                                app.origin_project = Some(project.clone());
                                app.rebuild();
                                // The agent opened from is shown now: its row
                                // revealed, beneath its managers when it has them.
                                let origin = pane.as_ref().and_then(|(session, id)| {
                                    app.panes
                                        .iter()
                                        .position(|p| p.session == *session && p.id == *id)
                                });
                                if let Some(index) = origin.filter(|_| !keyed_before_origin) {
                                    app.visit_origin(index);
                                    app.reveal(index);
                                }
                                if keyed_before_origin {
                                    // Placed already by the owner's own keys.
                                } else if let Some(index) = pane
                                    .and_then(|(session, pane)| app.origin_row(&session, &pane))
                                    .or_else(|| {
                                        app.rows.iter().position(|row| {
                                            row.kind == Kind::Session && row.label == project
                                        })
                                    })
                                {
                                    app.selected = index;
                                    app.keep_visible();
                                    // The projects view starts on the project;
                                    // its agents start on the one opened from.
                                    if let Some(project) =
                                        app.current_project().filter(|_| app.projects_view())
                                    {
                                        app.selected = project;
                                        app.keep_visible();
                                    }
                                }
                            }
                            app.reveal_launched();
                        }
                        Err(error) => {
                            app.error = error;
                            // The schedules that came first waited for the panes.
                            if first {
                                app.rebuild();
                            }
                        }
                    }
                }
            }
            if app.interaction.is_some() && app.selected_pane().is_none() {
                app.interaction = None;
                app.error = "The preview pane closed or restarted.".into();
            }
            let size = terminal.size()?;
            let captured =
                update_preview(&mut app, &terminals, size, preview_interval, &screens_wake);
            // Alt+Shift+E: the message in the owner's editor, the chooser
            // aside meanwhile; the event stream goes too, or it would read the
            // editor's keys.
            if let Some(text) = app.chats.as_mut().and_then(|chats| chats.take_edit()) {
                if let Some(chats) = app.chats.as_mut() {
                    chats.hide_images();
                }
                events = event::EventStream::new();
                let edited = in_editor(&mut terminal, &text)?;
                if let Some(chats) = app.chats.as_mut() {
                    chats.edited(edited);
                }
            }
            // Enter on an ask's multiline field: its text in the editor, as a message's.
            if let Some(text) = app.overview.as_mut().and_then(|screen| screen.take_edit()) {
                events = event::EventStream::new();
                let edited = in_editor(&mut terminal, &text)?;
                if let Some(screen) = app.overview.as_mut() {
                    screen.edited(edited);
                }
            }
            if captured.new {
                frames.new_to_show();
            }
            if frames.due(Instant::now()) {
                if std::mem::take(&mut resized) {
                    let size = terminal.size()?;
                    terminal.resize(size.into())?;
                }
                terminal.draw(|f| app.draw(f))?;
            }
            // A chat that frame showed first is read, and drawn so.
            if app.chats.as_mut().is_some_and(|chats| chats.look(false)) {
                terminal.draw(|f| app.draw(f))?;
            }
            if std::mem::take(&mut app.file_open_changed) {
                save_file_open(&app.file_open);
            }
            if app.interaction.is_some() && app.preview_area.is_empty() {
                app.interaction = None;
                app.error = "Preview is hidden; returned to navigation.".into();
            }
            if app.chat_typing && (app.preview_area.is_empty() || !app.chat_panel_shown()) {
                app.chat_typing = false;
            }
            let wait = frame_wait(&app, captured, preview_interval);
            let event = match pending.take() {
                Some(event) => event,
                None => match futures_core::Stream::poll_next(
                    std::pin::Pin::new(&mut events),
                    &mut event_context,
                ) {
                    std::task::Poll::Ready(Some(event)) => event?,
                    std::task::Poll::Ready(None) => return Ok(None),
                    std::task::Poll::Pending => {
                        if wake_receiver.recv_timeout(wait).is_ok() {
                            frames.new_to_show();
                        }
                        continue;
                    }
                },
            };
            frames.used(Instant::now());
            resized |= matches!(event, Event::Resize(..));
            // A pane typed into gets Alt+Esc as it came.
            let event = if app.interaction.is_some() {
                event
            } else {
                let (event, second) = escapes(event);
                pending = second;
                event
            };
            app.note_presence(&event, Instant::now());
            if matches!(event, Event::FocusGained | Event::FocusLost) {
                continue;
            }
            if matches!(&event, Event::Key(key) if key.kind != KeyEventKind::Release)
                && !app.rows.is_empty()
                && initial_project.as_ref().is_none_or(Option::is_some)
            {
                keyed_before_origin = true;
                // A launched agent not listed yet is not selected once the
                // owner has moved on: a key may be a hint they read before.
                if app.launch_dialog.is_none() {
                    app.launched = None;
                }
            }
            let abort = aborts(&app, &event);
            if let Event::Key(key) = &event
                && key.kind != KeyEventKind::Release
                && app.config.keys.action(*key) == Some(Action::FocusMaster)
            {
                initial_project = Some(None);
                origin_pending = None;
                app.focus_master();
                continue;
            }
            // An open dialog, then the tasks or schedules screen, takes the keys.
            if let Some((screen, context)) = app.keyed_screen() {
                let keyed = match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        screen.key(key, &context, &terminals)
                    }
                    Event::Paste(text) => {
                        screen.paste(&text);
                        Keyed::Stay
                    }
                    _ => Keyed::Stay,
                };
                match keyed {
                    Keyed::Stay => {}
                    Keyed::Close => app.close_keyed_screen(),
                    Keyed::Quit => leave!(None, abort),
                }
                continue;
            }
            // A close, stop, or rename over the overview takes its keys.
            if let Some(screen) = &mut app.overview
                && !matches!(
                    app.mode,
                    Mode::Kill { .. } | Mode::Stop(_) | Mode::Name { .. }
                )
            {
                let outcome = match event {
                    Event::Mouse(mouse) => screen.mouse(mouse, &app.icons),
                    Event::Paste(text) => {
                        screen.paste(&text);
                        crate::pages_ui::Outcome::Stay
                    }
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if app.config.keys.page_action(key) == Some(Action::Abort) {
                            return Ok(None);
                        }
                        app.error.clear();
                        app.notice.clear();
                        app.warning.clear();
                        screen.key(key, &app.config.keys, &app.icons)
                    }
                    _ => crate::pages_ui::Outcome::Stay,
                };
                if let Some(target) =
                    overview_outcome(&mut app, outcome, &terminals, &launch_terminal)?
                {
                    leave!(target, abort);
                }
                continue;
            }
            // The Chats view takes the rest, in place of the agents.
            if app.chats_shown {
                match app.chat_event(event, &terminals, &launch_terminal)? {
                    Some(Flow::Exit(target)) => leave!(target, abort),
                    Some(Flow::Native) => {
                        native = true;
                        return Ok(None);
                    }
                    Some(Flow::Stay) | None => {}
                }
                continue;
            }
            if app.chat_typing {
                match app.chat_panel_event(event, &terminals, &launch_terminal)? {
                    Some(Flow::Exit(target)) => leave!(target, abort),
                    Some(Flow::Native) => {
                        native = true;
                        return Ok(None);
                    }
                    Some(Flow::Stay) | None => {}
                }
                continue;
            }
            if let Some(target) = &app.interaction {
                let result = match &event {
                    Event::Key(key) if key.kind == KeyEventKind::Release => continue,
                    Event::Key(key)
                        if matches!(
                            app.config.keys.action(*key),
                            Some(Action::PreviewEnter | Action::PreviewExit)
                        ) =>
                    {
                        app.interaction = None;
                        continue;
                    }
                    Event::Key(key) => match crate::terminal::key_press(*key) {
                        Some(key) => terminals.type_into(target, &Typed::Key(key)),
                        None => Ok(()),
                    },
                    Event::Paste(text) => terminals.type_into(target, &Typed::Paste(text.clone())),
                    Event::Mouse(mouse)
                        if app
                            .preview_area
                            .contains(Position::new(mouse.column, mouse.row)) =>
                    {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => app.preview_scroll.shift(-3, 0),
                            MouseEventKind::ScrollDown => app.preview_scroll.shift(3, 0),
                            _ => {}
                        }
                        continue;
                    }
                    _ => continue,
                };
                if let Err(error) = result {
                    app.interaction = None;
                    app.error = error.to_string();
                }
                continue;
            }
            match keys::event(&mut app, event, &terminals, &launch_terminal)? {
                Flow::Stay => {}
                Flow::Exit(target) => leave!(target, abort),
                Flow::Native => {
                    native = true;
                    return Ok(None);
                }
            }
        }
    })();
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        event::DisableFocusChange,
        crossterm::style::Print("\x1b[>4;0m")
    );
    app.large_icons.clear();
    if let Some(chats) = app.chats.as_mut() {
        chats.clear_images();
    }
    ratatui::restore();
    bg.shown.store(true, std::sync::atomic::Ordering::Release);
    if let Ok(Some(target)) = &result {
        app.visit_target(target);
    }
    // Before the open: put back after it, the window zoomed again on the
    // pane active before, a manager's, not the agent opened.
    put_back_fit(&mut app, &terminals);
    let shown = (|| {
        if let Some(target) = result? {
            terminals.show(client.as_deref(), &target)?;
        } else if native {
            terminals.native_chooser(client.as_deref())?;
        }
        Ok(())
    })();
    // After the navigation, which it never holds up.
    if let Some(snapshot) = bg.last_seen.lock().unwrap().take() {
        snapshot.save();
    }
    shown
}

/// Two Escapes read in one chunk (a quick double Esc, or one over SSH or
/// tmux) arrive as Alt+Esc; the chooser takes them as the two they were.
fn escapes(event: Event) -> (Event, Option<Event>) {
    use crossterm::event::{KeyEvent, KeyModifiers};
    match event {
        Event::Key(key)
            if key.code == KeyCode::Esc
                && key.kind != KeyEventKind::Release
                && key.modifiers == KeyModifiers::ALT =>
        {
            let esc = Event::Key(KeyEvent::new_with_kind(
                KeyCode::Esc,
                KeyModifiers::NONE,
                key.kind,
            ));
            (esc.clone(), Some(esc))
        }
        event => (event, None),
    }
}

/// Whether `event` is the chooser's Abort, which closes it from anywhere,
/// whatever `exit_on_jump` says.
fn aborts(app: &App, event: &Event) -> bool {
    matches!(event, Event::Key(key)
        if key.kind != KeyEventKind::Release
            && app.config.keys.action(*key) == Some(Action::Abort))
}

/// `text` in the owner's editor, the chooser's screen given back to the
/// terminal meanwhile and taken again after.
fn in_editor(
    terminal: &mut ratatui::DefaultTerminal,
    text: &str,
) -> Result<Result<Option<String>>> {
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        event::DisableFocusChange,
        crossterm::style::Print("\x1b[>4;0m"),
        crossterm::terminal::LeaveAlternateScreen
    );
    let _ = crossterm::terminal::disable_raw_mode();
    let edited = crate::chat::editor::edit(text);
    crossterm::terminal::enable_raw_mode()?;
    execute!(
        std::io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        event::EnableMouseCapture,
        event::EnableBracketedPaste,
        event::EnableFocusChange,
        crossterm::style::Print("\x1b[>4;2m")
    )?;
    terminal.clear()?;
    Ok(edited)
}

/// What the overview's outcome does in the chooser: `Some` ends it, with
/// the pane to show.
fn overview_outcome(
    app: &mut App,
    outcome: crate::pages_ui::Outcome,
    terminals: &Terminals,
    launch_terminal: &Option<String>,
) -> Result<Option<Option<TerminalRef>>> {
    use crate::pages_ui::Outcome;
    match outcome {
        Outcome::Stay => {}
        Outcome::Close
            if app
                .overview
                .as_ref()
                .is_some_and(|screen| screen.standalone) =>
        {
            return Ok(Some(None));
        }
        Outcome::Close => app.overview = None,
        Outcome::Open(entry) => {
            if let Some(target) = app.open_overview(entry, terminals) {
                return Ok(Some(Some(target)));
            }
            if std::mem::take(&mut app.new_agent_wanted) {
                keys::new_agent(app, launch_terminal, None)?;
            }
        }
        Outcome::Act(action, entry) => app.overview_action(action, entry, terminals.socket()),
        // The launch dialog, over the overview, in the project the page named.
        Outcome::NewAgent { project, draft } => match project {
            Some(project) => keys::new_agent_in(app, launch_terminal, project, draft)?,
            None => keys::new_agent(app, launch_terminal, draft)?,
        },
        Outcome::Schedules => app.open_schedule_list(terminals.socket()),
        Outcome::Tasks => app.open_tasks(terminals.socket(), false),
        Outcome::Project(name) => app.open_project_named(&name),
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_escape_is_two_escapes_and_other_keys_pass() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
        let esc = key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(
            escapes(key(KeyCode::Esc, KeyModifiers::ALT)),
            (esc.clone(), Some(esc.clone()))
        );
        assert_eq!(escapes(esc.clone()), (esc, None));
        for other in [
            key(KeyCode::Esc, KeyModifiers::ALT | KeyModifiers::SHIFT),
            key(KeyCode::Char('q'), KeyModifiers::ALT),
            key(KeyCode::Enter, KeyModifiers::ALT),
        ] {
            assert_eq!(escapes(other.clone()), (other, None));
        }
    }

    /// A pty, raw already: the line discipline hands bytes over as they are.
    #[cfg(unix)]
    fn raw_pty() -> (std::fs::File, std::os::fd::OwnedFd) {
        use std::os::fd::{FromRawFd, OwnedFd};
        let (master, slave) = {
            let (mut master, mut slave) = (0, 0);
            // SAFETY: openpty writes two descriptors this test then owns.
            let opened = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(opened, 0, "openpty: {}", std::io::Error::last_os_error());
            // SAFETY: both are open and owned by nothing else.
            unsafe {
                (
                    std::fs::File::from_raw_fd(master),
                    OwnedFd::from_raw_fd(slave),
                )
            }
        };
        // SAFETY: termios is plain data, filled by tcgetattr.
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            assert_eq!(
                libc::tcgetattr(std::os::fd::AsRawFd::as_raw_fd(&slave), &mut termios),
                0
            );
            libc::cfmakeraw(&mut termios);
            assert_eq!(
                libc::tcsetattr(
                    std::os::fd::AsRawFd::as_raw_fd(&slave),
                    libc::TCSANOW,
                    &termios
                ),
                0
            );
        }
        (master, slave)
    }

    /// A key and a resize that are ready together are both read: a child on a
    /// pty of its own has both before it looks.
    #[cfg(unix)]
    #[test]
    fn a_key_and_a_resize_ready_together_are_both_read() {
        use std::io::{BufRead as _, Write as _};
        const CHILD: &str = "VENDETTA_TEST_KEY_AND_RESIZE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // The reader starts, and listens for both.
            assert!(!event::poll(Duration::ZERO).unwrap());
            eprintln!("READY");
            let mut unread = 0;
            while unread == 0 {
                // SAFETY: FIONREAD writes one int.
                assert_eq!(unsafe { libc::ioctl(0, libc::FIONREAD, &mut unread) }, 0);
                std::thread::yield_now();
            }
            // SAFETY: the reader handles the signal, in this thread, before this returns.
            assert_eq!(unsafe { libc::raise(libc::SIGWINCH) }, 0);
            let (mut key, mut resize) = (false, false);
            while !(key && resize) && event::poll(Duration::from_secs(5)).unwrap() {
                match event::read().unwrap() {
                    Event::Key(_) => key = true,
                    Event::Resize(..) => resize = true,
                    _ => {}
                }
            }
            eprintln!("READ key {key}, resize {resize}");
            return;
        }
        let (mut master, slave) = raw_pty();
        let name = concat!(
            module_path!(),
            "::a_key_and_a_resize_ready_together_are_both_read"
        );
        let name = name.split_once("::").map_or(name, |(_, rest)| rest);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            // Its size is asked of standard output where it has no /dev/tty.
            .stdout(std::process::Stdio::from(slave.try_clone().unwrap()))
            .stdin(std::process::Stdio::from(slave))
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(child.stderr.take().unwrap())
            .lines()
            .map(|line| line.unwrap());
        assert!(lines.any(|line| line.ends_with("READY")));
        master.write_all(b"x").unwrap();
        let rest: Vec<String> = lines.collect();
        assert!(child.wait().unwrap().success(), "{rest:?}");
        assert!(
            rest.iter()
                .any(|line| line.ends_with("READ key true, resize true")),
            "{rest:?}"
        );
    }

    /// Two Escapes that reach the terminal in one read are two Escapes: the
    /// test writes ESC ESC to a pty at once, and a copy of this test reading
    /// that pty as its terminal names the keys crossterm gives it.
    #[cfg(unix)]
    #[test]
    fn two_escapes_in_one_read_are_two_escapes() {
        use std::io::{Read as _, Write as _};
        const CHILD: &str = "VENDETTA_TEST_DOUBLE_ESC_CHILD";
        if std::env::var_os(CHILD).is_some() {
            crossterm::terminal::enable_raw_mode().unwrap();
            let mut keys = Vec::new();
            while keys.len() < 2 && event::poll(Duration::from_secs(5)).unwrap() {
                if let Event::Key(key) = event::read().unwrap() {
                    keys.push(format!(
                        "{:?}{}",
                        key.code,
                        if key.modifiers.is_empty() { "" } else { "+mod" }
                    ));
                }
            }
            let _ = crossterm::terminal::disable_raw_mode();
            println!("KEYS {}", keys.join(", "));
            return;
        }
        // Both written before the reader starts: one read takes them.
        let (mut master, slave) = raw_pty();
        master.write_all(b"\x1b\x1b").unwrap();
        let name = concat!(module_path!(), "::two_escapes_in_one_read_are_two_escapes");
        let name = name.split_once("::").map_or(name, |(_, rest)| rest);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::from(slave))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut out = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert!(child.wait().unwrap().success(), "{out}");
        let keys = out
            .lines()
            .find_map(|line| line.split_once("KEYS ").map(|(_, keys)| keys))
            .unwrap_or_else(|| panic!("{out}"));
        assert_eq!(keys, "Esc, Esc");
    }

    #[test]
    fn only_harnesses_that_declare_it_draw_large() {
        let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Nerd);
        let requested: Vec<String> = large_icon_requests(&icons)
            .into_iter()
            .map(|(provider, ..)| provider)
            .collect();
        assert_eq!(requested, ["codex", "omp"]);
        // Without Nerd Fonts the fallback is text, which draws as it is.
        let text = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
        assert!(large_icon_requests(&text).is_empty());
    }
}
