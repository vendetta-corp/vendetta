//! The chooser's loop: background reads, polling screens, capture, drawing, and events.

use super::*;

pub fn run(hosts: Hosts, client: Option<String>, config: Config, overview: bool) -> Result<()> {
    // Capture the invoking context before asynchronous discovery or navigation.
    // An explicit popup client takes precedence over inherited pane variables.
    // The origin is its session name plus the exact active pane, which selects
    // the current agent when its row is visible.
    // Launches started here follow the host the owner is looking through.
    let viewport = hosts.current_viewport(client.as_deref()).ok().flatten();
    let launch_host = viewport
        .as_deref()
        .and_then(|viewport| hosts.innermost_kind(viewport));
    let hosts = hosts.preferring(launch_host.clone());
    let mut initial_project = (|| {
        let pane = match client.as_deref() {
            Some(client) => hosts.innermost(client)?.pane,
            None => hosts.current_pane()?.1,
        };
        let pane = hosts
            .panes::<()>()
            .ok()?
            .into_iter()
            .find(|found| found.id == pane)?;
        let name = pane.session_name.clone();
        (!name.is_empty()).then_some(())?;
        // A direct launch's own pane is the chooser, not a useful selection.
        let own = chooser_ancestor(pane.pid);
        Some((
            name,
            (!own).then(|| (pane.session.clone(), pane.id.clone())),
        ))
    })();
    let refresh = Duration::from_millis(config.refresh_ms);
    let preview_interval = Duration::from_secs_f64(1.0 / f64::from(config.preview.fps));
    let (sender, receiver) = mpsc::sync_channel(1);
    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let worker_wake = wake_sender.clone();
    let screens_wake = wake_sender.clone();
    let waker = std::task::Waker::from(std::sync::Arc::new(UiWake(wake_sender.clone())));
    let worker_hosts = hosts.clone();
    let history_config = config.history.clone();
    std::thread::spawn(move || {
        // tmux gives the pane tree for navigation; the worker gives the agents
        // in it and their history, reread when it reports a change.
        let mut watcher: Option<crate::server::Server> = None;
        let mut listed: Vec<serde_json::Value> = Vec::new();
        let mut history = Vec::new();
        let mut teams = Teams::default();
        let mut files: Vec<crate::project_file_ui::File> = Vec::new();
        let mut files_error: Option<String> = None;
        let mut read_at: Option<Instant> = None;
        loop {
            let worker = (|| -> Result<()> {
                if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                    watcher = Some(crate::server::watch(
                        worker_hosts.socket(),
                        &[
                            vendetta_protocol::Topic::Agents,
                            vendetta_protocol::Topic::History,
                            vendetta_protocol::Topic::ProjectFiles,
                            vendetta_protocol::Topic::Harnesses,
                            vendetta_protocol::Topic::Resync,
                        ],
                    )?);
                    read_at = None;
                }
                let connection = watcher.as_ref().context("No worker connection")?;
                let mut changed = false;
                while connection.next_event(Duration::ZERO)?.is_some() {
                    changed = true;
                }
                if changed || read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10)) {
                    let agents = connection.call("list_agents", serde_json::json!({}))?;
                    // A worker that cannot say keeps the options last read.
                    let _ = crate::harnesses::read(connection);
                    let _ = crate::launch_options::read(connection);
                    let entries = connection.call(
                        "list_history",
                        serde_json::json!({"limit": history_config.max_entries}),
                    )?;
                    listed = agents["agents"].as_array().cloned().unwrap_or_default();
                    let mut recorded = entries["entries"].as_array().cloned().unwrap_or_default();
                    let mut machines = crate::machines_ui::assign(&mut listed);
                    machines.extend(crate::machines_ui::assign(&mut recorded));
                    teams = Teams::listed(&listed, &recorded);
                    teams.machines = machines;
                    // A worker without project files lists none.
                    if let Ok(listing) = connection.call("project_files", serde_json::json!({})) {
                        // One that does not read back keeps the last, and says so.
                        match crate::project_file_ui::parse(listing) {
                            Ok(listed) => {
                                files = listed;
                                files_error = None;
                            }
                            Err(error) => files_error = Some(error),
                        }
                    }
                    teams.files = files.clone();
                    teams.files_error = files_error.clone();
                    history = machine_entries_exited(&recorded, &listed)
                        .filter_map(|(value, exited)| {
                            let mut entry: vendetta_protocol::history::Entry =
                                serde_json::from_value(value.clone()).ok()?;
                            // Whether it exited is the worker's observation, not stored.
                            entry.exited = exited;
                            Some(entry)
                        })
                        .collect();
                    read_at = Some(Instant::now());
                }
                Ok(())
            })();
            if worker.is_err() {
                // Keep the last agents and history; the header names the problem.
                watcher = None;
            }
            let server = worker_hosts.server_key().unwrap_or_default();
            let result = worker_hosts
                .panes()
                .and_then(|mut panes| {
                    let current = worker_hosts.server_key()?;
                    anyhow::ensure!(
                        !server.is_empty() && server == current,
                        "The tmux server changed while refreshing; waiting for a fresh snapshot."
                    );
                    let unplaced = place_agents(&mut panes, &listed);
                    Ok((panes, unplaced, history.clone(), teams.clone(), server))
                })
                .map_err(|e| e.to_string());
            let schedules_observed_at = Instant::now();
            // The header's one line says what is wrong, not its causes.
            let schedules = worker_schedules(worker_hosts.socket())
                .map(|snapshot| (schedules_observed_at, snapshot))
                .map_err(|e| e.to_string());
            let result = (result, schedules);
            match sender.try_send(result) {
                Ok(()) => {
                    let _ = worker_wake.try_send(());
                }
                Err(mpsc::TrySendError::Disconnected(_)) => break,
                Err(mpsc::TrySendError::Full(_)) => {}
            }
            std::thread::sleep(refresh);
        }
    });
    let hub_receiver;
    let mut app = App::new(config);
    app.wake = Some(wake_sender.clone());
    // The chooser says it shows, so desktop panels make room, and hears the
    // Master key pressed where it shows.
    let (master_sender, masters) = mpsc::channel();
    let shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (socket, client, stop, wake) = (
            hosts.socket().to_path_buf(),
            client.clone(),
            shown.clone(),
            wake_sender.clone(),
        );
        std::thread::spawn(move || announce(&socket, client, &master_sender, &stop, &wake));
    }
    app.hide_exited = load_hide_exited();
    app.file_open = load_file_open();
    // Tasks come from whichever plugin serves the `tasks` service, through the
    // worker, reread when it reports a change to them or to what is served.
    // The worker serves the Master's tmux server, so other servers never read them.
    {
        let (hub_sender, hub_results) = mpsc::sync_channel(1);
        let (refresh, refresh_requests) = mpsc::sync_channel::<()>(1);
        let hub_wake = wake_sender.clone();
        let socket = hosts.socket().to_path_buf();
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
        let icon_hosts = hosts.clone();
        let icon_client = client.clone();
        std::thread::spawn(move || {
            let mut renderer = IconRenderer::new(&icon_hosts, icon_client.as_deref()).ok();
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
    if overview {
        app.overview = Some(crate::pages_ui::Screen::new(
            hosts.clone(),
            true,
            app.wake.clone(),
        ));
    }
    let mut terminal = ratatui::init();
    let mut native = false;
    let result = (|| -> Result<Option<TerminalRef>> {
        execute!(
            std::io::stdout(),
            event::EnableMouseCapture,
            event::EnableBracketedPaste,
            crossterm::style::Print("\x1b[>4;2m")
        )?;
        let mut events = event::EventStream::new();
        let mut event_context = std::task::Context::from_waker(&waker);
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
            app.poll_screens();
            if masters.try_recv().is_ok() {
                app.focus_master();
            }
            if let Some(outcome) = app
                .overview
                .as_mut()
                .and_then(crate::pages_ui::Screen::poll)
                && let Some(target) = overview_outcome(&mut app, outcome, &hosts, &launch_host)?
            {
                return Ok(target);
            }
            if let Some((clean, message)) = app.stopping.as_ref().and_then(|r| r.try_recv().ok()) {
                if clean {
                    app.notice = message;
                } else {
                    app.error = message;
                }
                app.stopping = None;
            }
            if let Some(outcome) = app.muting.as_ref().and_then(|r| r.try_recv().ok()) {
                match outcome {
                    Ok((agents, muted)) => {
                        let count = agents.len();
                        let plural = if count == 1 { "" } else { "s" };
                        app.notice = if muted {
                            format!(
                                "Muted {count} agent{plural}: only their own alerts and timers reach you."
                            )
                        } else {
                            format!("Unmuted {count} agent{plural}.")
                        };
                        // The worker's change event confirms it; show it now.
                        for key in agents {
                            if muted {
                                app.teams.muted.insert(key);
                            } else {
                                app.teams.muted.remove(&key);
                            }
                        }
                    }
                    Err(error) => app.error = error,
                }
                app.muting = None;
            }
            if let Some(outcome) = app.keeping.as_ref().and_then(|r| r.try_recv().ok()) {
                match outcome {
                    Ok((agents, kept)) => {
                        let count = agents.len();
                        let plural = if count == 1 { "" } else { "s" };
                        let them = if count == 1 { "it" } else { "them" };
                        app.notice = if kept {
                            format!(
                                "Kept {count} conversation{plural}: auto-delete never deletes {them}."
                            )
                        } else {
                            format!("Stopped keeping {count} conversation{plural}.")
                        };
                        for key in agents {
                            if kept {
                                app.teams.kept.insert(key);
                            } else {
                                app.teams.kept.remove(&key);
                            }
                        }
                    }
                    Err(error) => app.error = error,
                }
                app.keeping = None;
            }
            if let Some(changing) = &app.team_change {
                let outcome = match changing.try_recv() {
                    Ok(outcome) => Some(outcome),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                        "The team change's outcome is unknown; check the tree before trying again."
                            .into(),
                    )),
                };
                if let Some(outcome) = outcome {
                    match outcome {
                        Ok((notice, None)) => app.notice = notice,
                        Ok((notice, Some(warning))) => app.warning = format!("{notice} {warning}"),
                        Err(error) => app.error = error,
                    }
                    app.team_change = None;
                }
            }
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
                return Ok(Some(target));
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
            if let Some(dialog) = &mut app.team_dialog
                && let Some(notice) = dialog.outcome()
            {
                app.notice = notice;
                app.team_dialog = None;
            }
            if !matches!(
                app.mode,
                Mode::Jump { .. }
                    | Mode::Kill { .. }
                    | Mode::Stop(_)
                    | Mode::Rename(_)
                    | Mode::Name { .. }
                    | Mode::Absorb { .. }
                    | Mode::Release(_)
                    | Mode::ProjectFile(_)
            ) {
                while let Ok((result, schedules)) = receiver.try_recv() {
                    match schedules {
                        Ok((observed_at, snapshot)) => {
                            app.schedules = snapshot.records;
                            app.schedule_runs = snapshot.runs;
                            app.scheduler_running = snapshot.running;
                            if let Some(manager) = &mut app.schedule_manager {
                                manager.refresh(&app.schedules, observed_at);
                            }
                            app.worker_error = None;
                            app.rebuild();
                        }
                        Err(error) => app.worker_error = Some(error),
                    }
                    match result {
                        Ok((panes, unplaced, history, teams, server)) => {
                            app.server = server;
                            app.panes = panes;
                            app.unplaced = unplaced;
                            app.teams = teams;
                            app.update_history(history);
                            if let Some((origin, pane)) = initial_project.take() {
                                let project = app
                                    .panes
                                    .iter()
                                    .find(|pane| pane.session_name == origin)
                                    .map_or(origin.as_str(), Pane::project)
                                    .to_owned();
                                app.origin_project = Some(project.clone());
                                app.rebuild();
                                if let Some(index) = pane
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
            let preview_visible = app.schedule_manager.is_none()
                && app.tasks_screen.is_none()
                && app.people_screen.is_none()
                && app.overview.is_none()
                && app.preview_visible(size.width, size.height)
                && (app.selected_pane().is_some() || app.selected_machine().is_some())
                && !matches!(app.mode, Mode::Help);
            let capturing = preview_visible;
            // A machine agent's screen comes from the worker, by its process key.
            let target = preview_visible
                .then(|| {
                    app.selected_pane().map(Pane::location).or_else(|| {
                        app.selected_machine().map(|machine| {
                            TerminalRef::new(MACHINE_PREVIEW.into(), machine.process_key.clone())
                        })
                    })
                })
                .flatten();
            // A machine's screen is the worker's to give, on its own thread: a
            // machine slow to answer never holds the keys up.
            let machine_key = target
                .as_ref()
                .filter(|pane| pane.server == MACHINE_PREVIEW)
                .map(|pane| pane.target.clone());
            if let Some(key) = &machine_key {
                let screens = app.machine_screens.get_or_insert_with(|| {
                    crate::machines_ui::Screens::new(hosts.socket(), screens_wake.clone())
                });
                screens.want(Some((key, preview_interval)));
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
            } else if let Some(screens) = &app.machine_screens {
                screens.want(None);
            }
            if let Some(pane) = target.filter(|_| machine_key.is_none())
                && (Some(&pane) != app.preview_pane.as_ref()
                    || app.preview_time.elapsed() >= preview_interval)
            {
                // Schedule from capture start so capture/render time doesn't
                // accumulate on top of the frame interval.
                app.preview_time = Instant::now();
                if Some(&pane) != app.preview_pane.as_ref() {
                    app.preview_scroll = Scroll::default();
                }
                match crate::preview::capture(&hosts, &pane) {
                    Ok(preview) => {
                        fit_preview(&mut app, &hosts, &pane, preview.size());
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
            terminal.draw(|f| app.draw(f))?;
            if std::mem::take(&mut app.file_open_changed) {
                save_file_open(&app.file_open);
            }
            if app.interaction.is_some() && app.preview_area.is_empty() {
                app.interaction = None;
                app.error = "Preview is hidden; returned to navigation.".into();
            }
            let wait = if capturing {
                preview_interval
                    .saturating_sub(app.preview_time.elapsed())
                    .min(Duration::from_millis(100))
            } else {
                Duration::from_millis(100)
            };
            let event = match futures_core::Stream::poll_next(
                std::pin::Pin::new(&mut events),
                &mut event_context,
            ) {
                std::task::Poll::Ready(Some(event)) => event?,
                std::task::Poll::Ready(None) => return Ok(None),
                std::task::Poll::Pending => {
                    let _ = wake_receiver.recv_timeout(wait);
                    continue;
                }
            };
            if let Event::Key(key) = &event
                && key.kind != KeyEventKind::Release
                && app.config.keys.action(*key) == Some(Action::FocusMaster)
            {
                initial_project = None;
                app.focus_master();
                continue;
            }
            // An open dialog, then the tasks or schedules screen, takes the keys.
            if let Some((screen, context)) = app.keyed_screen() {
                let keyed = match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        screen.key(key, &context, &hosts)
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
                    Keyed::Quit => return Ok(None),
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
                if let Some(target) = overview_outcome(&mut app, outcome, &hosts, &launch_host)? {
                    return Ok(target);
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
                    Event::Key(key) => match crate::host::key_press(*key) {
                        Some(key) => hosts.type_into(target, &Typed::Key(key)),
                        None => Ok(()),
                    },
                    Event::Paste(text) => hosts.type_into(target, &Typed::Paste(text.clone())),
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
            match keys::event(&mut app, event, &hosts, &launch_host)? {
                Flow::Stay => {}
                Flow::Exit(target) => return Ok(target),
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
    ratatui::restore();
    shown.store(true, std::sync::atomic::Ordering::Release);
    if let Some(target) = result? {
        hosts.show(client.as_deref(), &target)?;
    } else if native {
        hosts.native_chooser(client.as_deref())?;
    }
    Ok(())
}

/// The preview's server key for a machine agent's screen, which the worker
/// serves: never a tmux server's.
const MACHINE_PREVIEW: &str = "\x1fmachine";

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
/// showed its window meanwhile sized it back. Hosts leave panes they may not
/// size as they are, and a failure leaves the preview showing the pane as is.
fn fit_preview(app: &mut App, hosts: &crate::host::Hosts, pane: &TerminalRef, size: (u16, u16)) {
    let area = app.preview_area;
    if area.is_empty() || size == (area.width, area.height) {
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
    app.preview_fit = Some((pane.clone(), area.width, area.height, Instant::now()));
    let _ = hosts.fit(pane, area.width, area.height);
}

fn save_file_open(open: &HashMap<String, bool>) {
    remember_value("project_file_open", serde_json::json!(open));
}

/// Schedules, the worker's state, and recent runs, as the worker sees them.
fn worker_schedules(socket: &std::path::Path) -> Result<vendetta_schedule::Snapshot> {
    let value = crate::server::shared(socket)?
        .request(&vendetta_protocol::rpc::schedules::ScheduleSnapshot {})?;
    Ok(vendetta_schedule::Snapshot {
        records: serde_json::from_value(value["records"].clone())?,
        running: value["running"] == true,
        runs: serde_json::from_value(value["runs"].clone())?,
    })
}

/// What the overview's outcome does in the chooser: `Some` ends it, with
/// the pane to show.
fn overview_outcome(
    app: &mut App,
    outcome: crate::pages_ui::Outcome,
    hosts: &Hosts,
    launch_host: &Option<String>,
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
            if let Some(target) = app.open_overview(entry, hosts) {
                return Ok(Some(Some(target)));
            }
        }
        Outcome::Act(action, entry) => app.overview_action(action, entry, hosts.socket()),
        // The launch dialog, over the overview, in the project the page named.
        Outcome::NewAgent { project, draft } => {
            if let Some(project) = project {
                app.select_session(&project);
            }
            keys::new_agent(app, launch_host, draft)?;
        }
        Outcome::Schedules => app.open_schedule_list(hosts.socket()),
        Outcome::Tasks => app.open_tasks(hosts.socket(), false),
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
