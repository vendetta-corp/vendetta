//! The chooser's loop: background reads, polling screens, capture, drawing, and events.

use super::*;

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
    // Where the chooser was opened from, found beside the first reads: it
    // matters only once they arrive.
    let (origin_sender, origin) = mpsc::sync_channel(1);
    {
        let (terminals, client) = (terminals.clone(), client.clone());
        std::thread::spawn(move || {
            let _ = origin_sender.send(origin_pane(&terminals, client.as_deref()));
        });
    }
    // Taken at the first panes that list it: `Some(None)` once used or not found.
    let mut initial_project: Option<Option<Origin>> = None;
    let mut origin_asked = false;
    let mut origin_pending: Option<(String, Instant)> = None;
    // A key pressed before the origin is placed: the owner has moved, and the
    // late placement keeps their selection.
    let mut keyed_before_origin = false;
    let refresh = Duration::from_millis(config.refresh_ms);
    let preview_interval = Duration::from_secs_f64(1.0 / f64::from(config.preview.fps));
    let (sender, receiver) = mpsc::sync_channel(1);
    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let worker_wake = wake_sender.clone();
    let screens_wake = wake_sender.clone();
    let waker = std::task::Waker::from(std::sync::Arc::new(UiWake(wake_sender.clone())));
    let worker_terminals = terminals.clone();
    let history_config = config.history.clone();
    // The worker's latest agents, history, and teams, which the panes thread
    // places in the panes it lists; `None` until the first read ends.
    let worker_state: std::sync::Arc<std::sync::Mutex<Option<WorkerRead>>> =
        std::sync::Arc::default();
    let (worker_read, worker_reads) = mpsc::sync_channel::<()>(1);
    {
        let (state, terminals) = (worker_state.clone(), worker_terminals.clone());
        let read = worker_read.clone();
        std::thread::spawn(move || {
            read_worker(&terminals, &history_config, &state, &read, refresh)
        });
    }
    // Schedules on their own, so a slow one holds nothing else up.
    let (schedules_sender, schedules_receiver) = mpsc::sync_channel(1);
    {
        let (socket, wake) = (worker_terminals.socket().to_path_buf(), worker_wake.clone());
        std::thread::spawn(move || {
            loop {
                let observed_at = Instant::now();
                // The header's one line says what is wrong, not its causes.
                let schedules = worker_schedules(&socket)
                    .map(|snapshot| (observed_at, snapshot))
                    .map_err(|e| e.to_string());
                match schedules_sender.try_send(schedules) {
                    Ok(()) => {
                        let _ = wake.try_send(());
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => break,
                    Err(mpsc::TrySendError::Full(_)) => {}
                }
                std::thread::sleep(refresh);
            }
        });
    }
    // Whether an install has replaced the binary the worker runs, asked every
    // 10 s on a connection of its own; the header asks for a restart.
    let worker_outdated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (socket, wake, outdated) = (
            worker_terminals.socket().to_path_buf(),
            worker_wake.clone(),
            worker_outdated.clone(),
        );
        std::thread::spawn(move || {
            let mut server: Option<crate::server::Server> = None;
            loop {
                if server.as_ref().is_none_or(crate::server::Server::closed) {
                    server = crate::server::dedicated(&socket).ok();
                }
                let now = server
                    .as_ref()
                    .and_then(|server| server.call("worker_status", serde_json::json!({})).ok())
                    .is_some_and(|status| {
                        status["replaced_binary"]
                            .as_str()
                            .is_some_and(|path| !path.is_empty())
                    });
                if outdated.swap(now, std::sync::atomic::Ordering::Relaxed) != now {
                    let _ = wake.try_send(());
                }
                std::thread::sleep(WORKER_STATUS_EVERY);
            }
        });
    }
    // What the tree last showed, saved as the chooser closes.
    let last_seen: std::sync::Arc<std::sync::Mutex<Option<Snapshot>>> = std::sync::Arc::default();
    {
        let last_seen = last_seen.clone();
        std::thread::spawn(move || {
            // tmux gives the pane tree for navigation; the worker gives the agents
            // in it and their history. What the tree showed when the chooser last
            // closed goes first, while this tmux server runs; then the panes go
            // once the worker's agents are in, or it could not say, and again as
            // either changes. A send waits for the loop to take the one before.
            if let Some(snapshot) = Snapshot::load()
                && worker_terminals
                    .server_key()
                    .is_ok_and(|server| server == snapshot.server)
            {
                let read = snapshot.worker_read();
                let mut panes = snapshot.panes;
                let unplaced = place_agents(&mut panes, &read.listed);
                let result = Ok((
                    panes,
                    unplaced,
                    read.history,
                    false,
                    read.teams,
                    snapshot.server,
                ));
                if sender.send(result).is_err() {
                    return;
                }
                let _ = worker_wake.try_send(());
            }
            loop {
                let server = worker_terminals.server_key().unwrap_or_default();
                let result = worker_terminals
                    .panes()
                    .and_then(|mut panes: Vec<Pane>| {
                        let current = worker_terminals.server_key()?;
                        anyhow::ensure!(
                            !server.is_empty() && server == current,
                            "The tmux server changed while refreshing; waiting for a fresh snapshot."
                        );
                        // Listed while the worker's first read runs, then waits for it.
                        let read = loop {
                            if let Some(read) = worker_state.lock().unwrap().clone() {
                                break read;
                            }
                            let _ = worker_reads.recv_timeout(refresh);
                        };
                        *last_seen.lock().unwrap() = Some(Snapshot {
                            server: server.clone(),
                            panes: panes.clone(),
                            agents: read.raw.agents.clone(),
                            entries: read.raw.entries.clone(),
                            files: read.raw.files.clone(),
                            projects: read.raw.projects.clone(),
                            sandboxes: read.raw.sandboxes.clone(),
                        });
                        let unplaced = place_agents(&mut panes, &read.listed);
                        Ok((
                            panes,
                            unplaced,
                            read.history,
                            read.history_listed,
                            read.teams,
                            server,
                        ))
                    })
                    .map_err(|e| e.to_string());
                if sender.send(result).is_err() {
                    break;
                }
                let _ = worker_wake.try_send(());
                // Again after the refresh interval, or at once when the worker's
                // agents or history change.
                let _ = worker_reads.recv_timeout(refresh);
            }
        });
    }
    let hub_receiver;
    let mut app = App::new(config);
    app.viewport = viewport.clone();
    let _unfit = Unfit(terminals.clone(), app.held_fit.clone());
    app.wake = Some(wake_sender.clone());
    // The chooser says it shows, so desktop panels make room, and hears the
    // Master key pressed where it shows.
    let (master_sender, masters) = mpsc::channel();
    let shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (socket, client, stop, wake) = (
            terminals.socket().to_path_buf(),
            client.clone(),
            shown.clone(),
            wake_sender.clone(),
        );
        std::thread::spawn(move || announce(&socket, client, &master_sender, &stop, &wake));
    }
    // The fonts as last seen draw at once; fontconfig, slow to ask, is asked
    // again beside the first reads, and a change redraws.
    let icons_checked = start_icons(&mut app, wake_sender.clone());
    app.hide_exited = load_hide_exited();
    app.visits = super::switcher::load_visits();
    app.folded_teams = super::rebuild::load_folded_teams();
    app.reading = true;
    app.file_open = load_file_open();
    // Tasks come from whichever plugin serves the `tasks` service, through the
    // worker, reread when it reports a change to them or to what is served.
    // The worker serves the Master's tmux server, so other servers never read them.
    {
        let (hub_sender, hub_results) = mpsc::sync_channel(1);
        let (refresh, refresh_requests) = mpsc::sync_channel::<()>(1);
        let hub_wake = wake_sender.clone();
        let socket = terminals.socket().to_path_buf();
        std::thread::spawn(move || {
            let mut watcher: Option<crate::server::Server> = None;
            loop {
                let result = (|| {
                    if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                        watcher = Some(crate::server::watch(
                            &socket,
                            &[
                                vendetta_protocol::Topic::Tasks,
                                vendetta_protocol::Topic::Services,
                                vendetta_protocol::Topic::Resync,
                            ],
                        )?);
                    }
                    let watcher = watcher.as_ref().context("No worker connection")?;
                    if !crate::tasks_ui::served(&watcher.call("services", serde_json::json!({}))?) {
                        return Ok(None);
                    }
                    watcher
                        .call(
                            "service_call",
                            serde_json::json!({"service": vendetta_protocol::tasks::SERVICE,
                                "method": vendetta_protocol::tasks::PROJECTION}),
                        )
                        .map(Some)
                })()
                .map_err(|error| format!("{error:#}"))
                .and_then(|snapshot| {
                    snapshot
                        .map(|snapshot| crate::tasks_ui::TaskList::parse(&snapshot))
                        .transpose()
                });
                let failed = result.is_err();
                if hub_sender.send(result).is_err() {
                    break;
                }
                let _ = hub_wake.try_send(());
                // Wait for a change, an edit made here, or a slow fallback.
                let deadline = Instant::now() + Duration::from_secs(if failed { 1 } else { 60 });
                while Instant::now() < deadline {
                    match refresh_requests.try_recv() {
                        Ok(()) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    let Some(connection) = watcher.as_ref().filter(|_| !failed) else {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    };
                    match connection.next_event(Duration::from_millis(200)) {
                        Ok(Some(_)) => break,
                        Ok(None) => {}
                        Err(_) => {
                            watcher = None;
                            break;
                        }
                    }
                }
            }
        });
        app.hub_refresh = Some(refresh);
        hub_receiver = Some(hub_results);
    }
    // Each harness's glyph drawn large, prepared off the loop whenever the
    // worker's harnesses change.
    let (icon_request, icon_requests) = mpsc::channel::<Vec<(String, char, [u8; 3])>>();
    let (icon_sender, icon_receiver) = mpsc::sync_channel(1);
    let mut icons_drawn = None;
    if app.config.large_icons {
        let icon_terminals = terminals.clone();
        let icon_client = client.clone();
        std::thread::spawn(move || {
            let mut renderer = IconRenderer::new(&icon_terminals, icon_client.as_deref()).ok();
            for request in icon_requests {
                let icons: Vec<(String, LargeIcon)> = request
                    .into_iter()
                    .filter_map(|(provider, glyph, rgb)| {
                        Some((provider, renderer.as_mut()?.prepare(glyph, rgb).ok()?))
                    })
                    .collect();
                if icon_sender.send(icons).is_err() {
                    return;
                }
                let _ = wake_sender.try_send(());
            }
        });
    }
    // Whether the terminal draws images, for chats' photos and chips.
    let graphics_checked = {
        let terminals = terminals.clone();
        let client = client.clone();
        crate::background(move || {
            crate::graphics::Graphics::detect(&terminals, client.as_deref()).ok()
        })
    };
    let mut graphics_checked = Some(graphics_checked);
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
            // Modified keys (Shift+Enter), in either of tmux's formats: the
            // crossterm in vendor/ reads xterm's `CSI 27;…~` too.
            crossterm::style::Print("\x1b[>4;2m")
        )?;
        let mut events = event::EventStream::new();
        // The second Escape of an Alt+Esc split by `escapes`.
        let mut pending: Option<Event> = None;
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
                let _ = icon_request.send(large_icon_requests(&app.icons));
            }
            if let Ok(icons) = icon_receiver.try_recv() {
                app.large_icons = icons
                    .into_iter()
                    .filter_map(|(provider, icon)| Some((provider, icon.start().ok()?)))
                    .collect();
            }
            if let Some(graphics) = graphics_checked.as_ref().and_then(|g| g.try_recv().ok()) {
                graphics_checked = None;
                app.set_graphics(graphics);
            }
            app.poll_screens();
            if let Some(chats) = app.chats.as_mut() {
                chats.poll();
                // A plugin's chat menu item asked to show its page.
                if let Some((plugin, page)) = chats.take_follow() {
                    app.open_plugin_page(&plugin, &page, &terminals);
                }
            }
            if let Some(ranges) = icons_checked.as_ref().and_then(|r| r.try_recv().ok())
                && ranges != app.icons.ranges()
            {
                remember_value(FONT_RANGES, serde_json::json!(ranges));
                app.icons = IconSet::with_ranges(app.config.icons, ranges);
            }
            if masters.try_recv().is_ok() {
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
                    Restarted::Busy(target) if matches!(app.mode, Mode::Normal) => {
                        app.mode = Mode::Restart {
                            target,
                            force: true,
                        };
                    }
                    Restarted::Busy(target) => {
                        app.error = format!(
                            "{} is working or waiting on a question; it was not restarted.",
                            target_name(&target)
                        );
                    }
                    Restarted::Failed(message) => app.error = message,
                }
            }
            for mark in [Mark::Mute, Mark::Keep] {
                let Some(outcome) = app.marking(mark).as_ref().and_then(|r| r.try_recv().ok())
                else {
                    continue;
                };
                match outcome {
                    Ok((agents, on)) => {
                        app.notice = mark.done(agents.len(), on);
                        // The worker's change event confirms it; show it now.
                        let set = mark.set_mut(&mut app.teams);
                        for key in agents {
                            if on {
                                set.insert(key);
                            } else {
                                set.remove(&key);
                            }
                        }
                    }
                    Err(error) => app.error = error,
                }
                *app.marking(mark) = None;
            }
            app.poll_team_change();
            while let Some(result) = hub_receiver.as_ref().and_then(|r| r.try_recv().ok()) {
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
                app.launched_target = target.map(|target| target.location());
                // A manager without its brief keeps the dialog open to say so.
                if dialog.manager() && !dialog.warned() {
                    app.notice = "The new manager has its brief.".into();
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
            app.worker_outdated = worker_outdated.load(std::sync::atomic::Ordering::Relaxed);
            if !matches!(
                app.mode,
                Mode::Jump { .. }
                    | Mode::Kill { .. }
                    | Mode::Stop(_)
                    | Mode::Restart { .. }
                    | Mode::Rename(_)
                    | Mode::Name { .. }
                    | Mode::Absorb { .. }
                    | Mode::Release(_)
                    | Mode::DeleteElsewhere(_)
                    | Mode::ProjectFile(_)
            ) {
                while let Ok(schedules) = schedules_receiver.try_recv() {
                    match schedules {
                        Ok((observed_at, snapshot)) => {
                            app.schedules = snapshot.records;
                            app.schedule_runs = snapshot.runs;
                            app.scheduler_running = snapshot.running;
                            if let Some(manager) = &mut app.schedule_manager {
                                manager.refresh(&app.schedules, observed_at);
                            }
                            app.worker_error = None;
                            // Not before the panes, read well or not: the tree shows whole.
                            if !app.reading {
                                app.rebuild();
                            }
                        }
                        Err(error) => app.worker_error = Some(error),
                    }
                }
                while let Ok(result) = receiver.try_recv() {
                    app.reading = false;
                    match result {
                        Ok((panes, unplaced, history, listed, teams, server)) => {
                            app.server = server;
                            app.panes = panes;
                            app.unplaced = unplaced;
                            app.teams = teams;
                            // The worker's first listing takes its own order: the
                            // snapshot's was the last chooser's, not this one's.
                            let first = listed && !app.history_listed;
                            app.history_listed |= listed;
                            app.refresh_history(history, !first);
                            if !origin_asked {
                                origin_asked = true;
                                // Found by now, or not worth waiting for.
                                match origin.recv_timeout(Duration::from_millis(500)) {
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
                            if let Some(target) = app.launched_target.clone()
                                && let Some(index) =
                                    app.panes.iter().position(|pane| pane.location() == target)
                            {
                                app.reveal(index);
                                app.launched_chat(index);
                                app.launched_target = None;
                            }
                        }
                        Err(error) => app.error = error,
                    }
                }
            }
            if app.interaction.is_some() && app.selected_pane().is_none() {
                app.interaction = None;
                app.error = "The preview pane closed or restarted.".into();
            }
            let size = terminal.size()?;
            let preview_shown = app.schedule_manager.is_none()
                && app.tasks_screen.is_none()
                && app.people_screen.is_none()
                && app.overview.is_none()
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
            let capturing = preview_shown
                && !chat_panel
                && (app.selected_pane().is_some() || app.worker_screen().is_some());
            let target = capturing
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
            if let Some(pane) = target.filter(|_| sandbox_key.is_none())
                && (Some(&pane) != app.preview_pane.as_ref()
                    || app.preview_time.elapsed() >= preview_interval)
            {
                // Schedule from capture start so capture/render time doesn't
                // accumulate on top of the frame interval.
                app.preview_time = Instant::now();
                if Some(&pane) != app.preview_pane.as_ref() {
                    app.preview_scroll = Scroll::default();
                }
                match crate::preview::capture(&terminals, &pane) {
                    Ok(preview) => {
                        fit_preview(&mut app, &terminals, &pane, preview.size());
                        app.preview = Some(preview);
                        app.preview_error.clear();
                    }
                    Err(error) => {
                        app.preview = None;
                        app.preview_error = error.to_string();
                    }
                }
                app.preview_pane = Some(pane);
            }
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
            terminal.draw(|f| app.draw(f))?;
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
            let wait = if capturing {
                preview_interval
                    .saturating_sub(app.preview_time.elapsed())
                    .min(Duration::from_millis(100))
            } else {
                Duration::from_millis(100)
            };
            let event = match pending.take() {
                Some(event) => event,
                None => match futures_core::Stream::poll_next(
                    std::pin::Pin::new(&mut events),
                    &mut event_context,
                ) {
                    std::task::Poll::Ready(Some(event)) => event?,
                    std::task::Poll::Ready(None) => return Ok(None),
                    std::task::Poll::Pending => {
                        let _ = wake_receiver.recv_timeout(wait);
                        continue;
                    }
                },
            };
            // A pane typed into gets Alt+Esc as it came.
            let event = if app.interaction.is_some() {
                event
            } else {
                let (event, second) = escapes(event);
                pending = second;
                event
            };
            if matches!(&event, Event::Key(key) if key.kind != KeyEventKind::Release)
                && !app.rows.is_empty()
                && initial_project.as_ref().is_none_or(Option::is_some)
            {
                keyed_before_origin = true;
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
                    Keyed::Page { plugin, page } => {
                        app.close_keyed_screen();
                        app.open_plugin_page(&plugin, &page, &terminals);
                    }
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
        crossterm::style::Print("\x1b[>4;0m")
    );
    app.large_icons.clear();
    if let Some(chats) = app.chats.as_mut() {
        chats.clear_images();
    }
    ratatui::restore();
    shown.store(true, std::sync::atomic::Ordering::Release);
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
    if let Some(snapshot) = last_seen.lock().unwrap().take() {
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

/// How often the preview reads a screen through the worker.
const WORKER_SCREEN_INTERVAL: Duration = Duration::from_secs(1);
/// How often the chooser asks whether an install replaced the worker's binary.
const WORKER_STATUS_EVERY: Duration = Duration::from_secs(10);

/// The preview's server key for a sandbox agent's screen, which the worker
/// serves: never a tmux server's.
const SANDBOX_PREVIEW: &str = "\x1fsandbox";

/// Whether exited conversations were hidden when the chooser last changed it.
fn load_hide_exited() -> bool {
    remembered("hide_exited").unwrap_or(false)
}

/// The project file rows the owner opened or folded, by folder.
fn load_file_open() -> HashMap<String, bool> {
    chooser_choices()["project_file_open"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(folder, open)| Some((folder.clone(), open.as_bool()?)))
        .collect()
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
fn put_back_fit(app: &mut App, terminals: &crate::terminal::Terminals) {
    let held = app.held_fit.borrow_mut().take();
    if let Some(held) = held {
        let _ = terminals.unfit(&held, true);
    }
    app.preview_fit = None;
}

/// Puts back the window the preview held as the chooser closes on an error
/// or a panic; a chooser that opens something puts it back first.
pub(super) struct Unfit(
    Terminals,
    std::rc::Rc<std::cell::RefCell<Option<TerminalRef>>>,
);

impl Drop for Unfit {
    fn drop(&mut self) {
        if let Some(held) = self.1.borrow_mut().take() {
            let _ = self.0.unfit(&held, true);
        }
    }
}

fn save_file_open(open: &HashMap<String, bool>) {
    remember_value("project_file_open", serde_json::json!(open));
}

/// Where the chooser remembers the Nerd Font code points it last found.
const FONT_RANGES: &str = "nerd_font_ranges";

/// Sets the chooser's icons: in `auto`, from the fonts it remembers, with a
/// receiver of the fonts as fontconfig lists them now, or, remembering none,
/// from fontconfig at once.
fn start_icons(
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

/// What the worker last said of its agents and history, and the teams in them.
#[derive(Clone, Default)]
struct WorkerRead {
    listed: Vec<serde_json::Value>,
    history: Vec<vendetta_protocol::history::Entry>,
    teams: Teams,
    /// Whether `history` is the worker's own listing, not a snapshot's kept
    /// until it lists one.
    history_listed: bool,
    /// The replies it came from.
    raw: std::sync::Arc<Replies>,
}

/// The worker's replies as it gave them: agents, history, project files,
/// projects, and sandboxes.
#[derive(Default)]
struct Replies {
    agents: Vec<serde_json::Value>,
    entries: Vec<serde_json::Value>,
    files: Option<serde_json::Value>,
    projects: Option<serde_json::Value>,
    sandboxes: Option<serde_json::Value>,
}

impl WorkerRead {
    /// The tree's reading of the worker's replies, sandboxes assigned anew.
    fn new(
        agents: Vec<serde_json::Value>,
        entries: Vec<serde_json::Value>,
        files: Option<serde_json::Value>,
        projects: Option<serde_json::Value>,
        sandboxes_listed: Option<serde_json::Value>,
    ) -> Self {
        let (mut listed, mut recorded) = (agents.clone(), entries.clone());
        let mut sandboxes = crate::sandboxes_ui::assign(&mut listed);
        sandboxes.extend(crate::sandboxes_ui::assign(&mut recorded));
        let mut teams = Teams::listed(&listed, &recorded);
        teams.sandboxes = sandboxes;
        teams.read_projects(&listed, &recorded);
        teams.sandbox_projects = sandboxes_listed
            .as_ref()
            .map(crate::sandboxes_ui::projects)
            .unwrap_or_default();
        match files.clone().map(crate::project_file_ui::parse) {
            Some(Ok(listed)) => teams.files = listed,
            Some(Err(error)) => teams.files_error = Some(error),
            None => {}
        }
        if let Some(listing) = &projects {
            teams.set_projects(
                serde_json::from_value(listing["projects"].clone()).unwrap_or_default(),
            );
        }
        let history = sandbox_entries_exited(&recorded, &listed)
            .filter_map(|(value, exited)| {
                let mut entry: vendetta_protocol::history::Entry =
                    serde_json::from_value(value.clone()).ok()?;
                // Whether it exited is the worker's observation, not stored.
                entry.exited = exited;
                Some(entry)
            })
            .collect();
        Self {
            listed,
            history,
            teams,
            history_listed: false,
            raw: std::sync::Arc::new(Replies {
                agents,
                entries,
                files,
                projects,
                sandboxes: sandboxes_listed,
            }),
        }
    }
}

/// What the tree last showed: the tmux server, its panes, and the worker's
/// replies, kept beside the chooser's choices so the next chooser draws at
/// once. Pane IDs are never reused while a tmux server runs; another server's
/// snapshot is never drawn.
#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    server: String,
    panes: Vec<Pane>,
    agents: Vec<serde_json::Value>,
    entries: Vec<serde_json::Value>,
    files: Option<serde_json::Value>,
    /// `list_projects`, for the headers' names.
    #[serde(default)]
    projects: Option<serde_json::Value>,
    /// `list_sandboxes`, for the sandbox projects with no agents.
    #[serde(default)]
    sandboxes: Option<serde_json::Value>,
}

impl Snapshot {
    fn path() -> std::path::PathBuf {
        vendetta_protocol::state_directory().join("chooser-snapshot.json")
    }

    fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }

    fn save(&self) {
        let path = Self::path();
        let temporary = path.with_extension(format!("json.{}", std::process::id()));
        let saved =
            vendetta_protocol::private_state_directory(&vendetta_protocol::state_directory())
                .and_then(|()| {
                    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&temporary)?
                        .write_all(&serde_json::to_vec(self)?)?;
                    std::fs::rename(&temporary, &path)?;
                    Ok(())
                });
        if saved.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }

    fn worker_read(&self) -> WorkerRead {
        WorkerRead::new(
            self.agents.clone(),
            self.entries.clone(),
            self.files.clone(),
            self.projects.clone(),
            self.sandboxes.clone(),
        )
    }
}

/// Reads the worker's agents, then its history, into `state`, again when it
/// reports a change or every ten seconds, saying so on `read` after each. The
/// agents go out before the history, which is slower to list, so the tree
/// shows without waiting for it. A worker that cannot say keeps the last read.
fn read_worker(
    terminals: &Terminals,
    history_config: &crate::config::History,
    state: &std::sync::Mutex<Option<WorkerRead>>,
    read: &mpsc::SyncSender<()>,
    refresh: Duration,
) {
    let mut watcher: Option<crate::server::Server> = None;
    // The replies as the worker gave them; each read assigns sandboxes anew.
    let mut agents: Vec<serde_json::Value> = Vec::new();
    let mut entries: Vec<serde_json::Value> = Vec::new();
    // The last project files that read back.
    let mut files: Option<serde_json::Value> = None;
    // The last `list_projects` that read back.
    let mut projects: Option<serde_json::Value> = None;
    let mut files_error: Option<String> = None;
    // The last `list_sandboxes`: the sandbox projects, agents or none.
    let mut sandboxes: Option<serde_json::Value> = None;
    let mut read_at: Option<Instant> = None;
    // Until the worker lists them, the history and the rest the tree drew from
    // its snapshot stay: the agents go out first, and with nothing else they
    // emptied the history, keys pressed meanwhile finding no rows.
    if let Some(snapshot) = Snapshot::load()
        && terminals
            .server_key()
            .is_ok_and(|server| server == snapshot.server)
    {
        entries = snapshot.entries;
        files = snapshot.files;
        sandboxes = snapshot.sandboxes;
    }
    // Tests hold the first read back to see what draws before it.
    if let Some(delay) = std::env::var("VENDETTA_TEST_CHOOSER_READ_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        std::thread::sleep(Duration::from_millis(delay));
    }
    let history_listed = std::cell::Cell::new(false);
    // This worker's name in its fleet, which its own agents' places name.
    let own_worker: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let publish = |agents: &[serde_json::Value],
                   entries: &[serde_json::Value],
                   files: &Option<serde_json::Value>,
                   files_error: &Option<String>,
                   projects: &Option<serde_json::Value>,
                   sandboxes: &Option<serde_json::Value>| {
        let mut worker = WorkerRead::new(
            agents.to_vec(),
            entries.to_vec(),
            files.clone(),
            projects.clone(),
            sandboxes.clone(),
        );
        if files_error.is_some() {
            worker.teams.files_error = files_error.clone();
        }
        worker.history_listed = history_listed.get();
        worker.teams.own_worker = own_worker.borrow().clone();
        *state.lock().unwrap() = Some(worker);
        let _ = read.try_send(());
    };
    loop {
        let worker = (|| -> Result<()> {
            if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                watcher = Some(crate::server::watch(
                    terminals.socket(),
                    &[
                        vendetta_protocol::Topic::Agents,
                        vendetta_protocol::Topic::History,
                        vendetta_protocol::Topic::ProjectFiles,
                        vendetta_protocol::Topic::Projects,
                        vendetta_protocol::Topic::Sandboxes,
                        vendetta_protocol::Topic::Harnesses,
                        vendetta_protocol::Topic::Resync,
                    ],
                )?);
                read_at = None;
            }
            let connection = watcher.as_ref().context("No worker connection")?;
            let mut changed = false;
            // Records change seldom: reread them when the worker says so.
            let mut records = projects.is_none();
            let mut seen = |event: vendetta_protocol::Event| {
                changed = true;
                records |= matches!(
                    event,
                    vendetta_protocol::Event::Projects | vendetta_protocol::Event::Resync
                );
            };
            if read_at.is_some()
                && let Some(event) = connection.next_event(refresh)?
            {
                seen(event);
            }
            while let Some(event) = connection.next_event(Duration::ZERO)? {
                seen(event);
            }
            let due = read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10));
            if changed || due {
                // A worker that cannot say keeps the options last read. Both
                // before the agents are drawn: the harnesses name their badges and
                // the views the tree cycles, and the options the provider a new
                // agent starts with.
                let _ = crate::launch_options::read(connection);
                let _ = crate::harnesses::read(connection);
                // A worker that cannot say keeps the name last read.
                if (records || due)
                    && let Ok(status) = connection.call("coordinator_status", serde_json::json!({}))
                {
                    *own_worker.borrow_mut() = status["worker_name"]
                        .as_str()
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned);
                }
                let listed = connection.call("list_agents", serde_json::json!({}))?;
                agents = listed["agents"].as_array().cloned().unwrap_or_default();
                // A worker that cannot list sandboxes keeps the last listing.
                if let Ok(listing) = connection.call("list_sandboxes", serde_json::json!({})) {
                    sandboxes = Some(listing);
                }
                publish(
                    &agents,
                    &entries,
                    &files,
                    &files_error,
                    &projects,
                    &sandboxes,
                );
                // The headers' names; a worker that cannot say keeps the last.
                if (records || due)
                    && let Ok(listing) = connection.call("list_projects", serde_json::json!({}))
                    && projects.as_ref() != Some(&listing)
                {
                    projects = Some(listing);
                    publish(
                        &agents,
                        &entries,
                        &files,
                        &files_error,
                        &projects,
                        &sandboxes,
                    );
                }
                let recorded = connection.call(
                    "list_history",
                    serde_json::json!({"limit": history_config.max_entries}),
                )?;
                entries = recorded["entries"].as_array().cloned().unwrap_or_default();
                history_listed.set(true);
                // A worker without project files lists none.
                if let Ok(listing) = connection.call("project_files", serde_json::json!({})) {
                    // One that does not read back keeps the last, and says so.
                    match crate::project_file_ui::parse(listing.clone()) {
                        Ok(_) => {
                            files = Some(listing);
                            files_error = None;
                        }
                        Err(error) => files_error = Some(error),
                    }
                }
                publish(
                    &agents,
                    &entries,
                    &files,
                    &files_error,
                    &projects,
                    &sandboxes,
                );
                read_at = Some(Instant::now());
            }
            Ok(())
        })();
        if worker.is_err() {
            // Keep the last agents and history; the header names the problem.
            watcher = None;
            if state.lock().unwrap().is_none() {
                publish(
                    &agents,
                    &entries,
                    &files,
                    &files_error,
                    &projects,
                    &sandboxes,
                );
            }
            std::thread::sleep(refresh);
        }
    }
}

/// Where the chooser was opened from: its project, and its pane's session
/// and ID when that pane is not the chooser's own.
type Origin = (String, Option<(String, String)>);

/// The pane the chooser was opened from.
fn origin_pane(terminals: &Terminals, client: Option<&str>) -> Option<String> {
    match client {
        Some(client) => Some(terminals.innermost(client)?.pane),
        None => Some(terminals.current_pane()?.1),
    }
}

/// The project of the pane the chooser was opened from, and that pane
/// when it is not the chooser's own.
fn origin_project(panes: &[Pane], origin: &str) -> Option<Origin> {
    let pane = panes.iter().find(|found| found.id == origin)?;
    let name = pane.session_name.clone();
    (!name.is_empty()).then_some(())?;
    // A direct launch's own pane is the chooser, not a useful selection.
    let own = chooser_ancestor(pane.pid);
    Some((
        name,
        (!own).then(|| (pane.session.clone(), pane.id.clone())),
    ))
}

/// Schedules, the worker's state, and recent runs, as the worker sees them.
fn worker_schedules(socket: &std::path::Path) -> Result<vendetta_schedule::Snapshot> {
    crate::server::shared(socket)?.request(&vendetta_protocol::rpc::schedules::ScheduleSnapshot {})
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
        Outcome::NewAgent { project, draft } => {
            if let Some(project) = project {
                app.select_session(&project);
            }
            keys::new_agent(app, launch_terminal, draft)?;
        }
        Outcome::Schedules => app.open_schedule_list(terminals.socket()),
        Outcome::Tasks => app.open_tasks(terminals.socket(), false),
        Outcome::Project(name) => app.open_project_named(&name),
    }
    Ok(None)
}

/// Tells the worker this chooser shows, on a connection of its own, until
/// `stop`; again after the worker restarts. Each `focus_master` event for
/// this process sends on `master`.
fn announce(
    socket: &std::path::Path,
    client: Option<String>,
    master: &mpsc::Sender<()>,
    stop: &std::sync::atomic::AtomicBool,
    wake: &mpsc::SyncSender<()>,
) {
    use vendetta_protocol::{Event, Topic, rpc::desktop::ChooserShown};
    let me = std::process::id();
    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        let connection = crate::server::watch(socket, &[Topic::Choosers]).and_then(|server| {
            server.request(&ChooserShown {
                client: client.clone(),
            })?;
            Ok(server)
        });
        let Ok(connection) = connection else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(Event::FocusMaster { pid })) if pid == me => {
                    if master.send(()).is_err() {
                        return;
                    }
                    let _ = wake.try_send(());
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
}

/// Each listed harness that declares its glyph large and whose glyph is one
/// character, with its colour.
fn large_icon_requests(icons: &IconSet) -> Vec<(String, char, [u8; 3])> {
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

    /// Two Escapes that reach the terminal in one read are two Escapes: the
    /// test writes ESC ESC to a pty at once, and a copy of this test reading
    /// that pty as its terminal names the keys crossterm gives it.
    #[cfg(unix)]
    #[test]
    fn two_escapes_in_one_read_are_two_escapes() {
        use std::io::{Read as _, Write as _};
        use std::os::fd::{FromRawFd, OwnedFd};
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
        let (mut master, slave) = {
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
        // Raw already, so the line discipline hands both bytes over as they are,
        // and both written before the reader starts: one read takes them.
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
